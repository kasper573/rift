//! How what leads on to another page is pressed: a click goes there, a middle click opens it apart.

use egui::Response;

/// A press of a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkPress {
    /// Whether what it leads to opens apart from what stands in front.
    pub apart: bool,
}

/// How the link `response` was pressed now, if it was.
pub fn pressed(response: &Response) -> Option<LinkPress> {
    let apart = response.middle_clicked();
    (apart || response.clicked()).then_some(LinkPress { apart })
}
