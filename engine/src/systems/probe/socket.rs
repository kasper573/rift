use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock};

use bevy::app::AppExit;
use serde::de::DeserializeOwned;

use crate::core::work::{OffFrame, service, wait_for};

/// The driver asks with a line and waits for its answer: a frame after it answers a question of
/// `Q`, and any other line is answered on the socket's own thread.
pub struct ProbeSocket<Q> {
    asked: Receiver<Q>,
    answers: Answers,
    ended: Arc<OnceLock<AppExit>>,
}

/// Where answers go, from whichever thread has one. A driver that hung up wants no more of them.
#[derive(Clone)]
pub struct Answers(Arc<Mutex<TcpStream>>);

impl Answers {
    pub fn give(&self, answer: &str) {
        let mut stream = self.0.lock().expect("the probe's answers");
        let _ = writeln!(stream, "{answer}");
    }
}

impl<Q: DeserializeOwned + Send + 'static> ProbeSocket<Q> {
    /// Connects to the driver at `driver`, answering every line that isn't a question of `Q` with
    /// what `otherwise` says of it, or with none where that tells why there is no answer: the
    /// driver is at fault then, and nothing it asks after that is heard.
    pub fn connect(
        driver: SocketAddr,
        mut otherwise: impl FnMut(&str, &OffFrame) -> Result<String, String> + Send + 'static,
    ) -> ProbeSocket<Q> {
        let stream = TcpStream::connect(driver)
            .unwrap_or_else(|error| panic!("the probe's driver at {driver}: {error}"));
        // A line goes out in pieces, and the probe asks and answers one at a time: held back for
        // the peer's delayed acknowledgement, each piece after the first would cost tens of ms.
        stream
            .set_nodelay(true)
            .expect("the probe's socket sends at once");
        let questions = stream
            .try_clone()
            .expect("a second handle on the probe socket");
        let answers = Answers(Arc::new(Mutex::new(stream)));
        let (ask, asked) = channel();
        let ended = Arc::new(OnceLock::new());
        let (thread_answers, ends) = (answers.clone(), ended.clone());
        service(move || {
            let mut questions = BufReader::new(questions);
            let mut line = String::new();
            // A line cut short is the driver's last: it hung up within it.
            while questions.read_line(&mut line).is_ok() && line.ends_with('\n') {
                let asked = line.trim_end();
                match serde_json::from_str::<Q>(asked) {
                    Ok(question) => {
                        if ask.send(question).is_err() {
                            return;
                        }
                    }
                    Err(_) => match wait_for(|off| otherwise(asked, off)) {
                        Ok(answer) => thread_answers.give(&answer),
                        Err(why) => {
                            bevy::log::error!("the probe's driver asked {asked}: {why}");
                            let _ = ends.set(AppExit::error());
                            return;
                        }
                    },
                }
                line.clear();
            }
            let _ = ends.set(AppExit::Success);
        });
        ProbeSocket {
            asked,
            answers,
            ended,
        }
    }

    /// How the program is to end, once its driver hung up or asked what has no answer: from its own
    /// loop, as when its window is closed.
    pub fn ended(&self) -> Option<AppExit> {
        self.ended.get().cloned()
    }

    /// The frame questions asked since the last frame.
    pub fn asked(&self) -> Vec<Q> {
        self.asked.try_iter().collect()
    }

    pub fn answers(&self) -> Answers {
        self.answers.clone()
    }
}
