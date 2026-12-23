use serde::{Deserialize, Serialize};
use ui::ink;

use crate::core::content::{Content, ImageRef};
use crate::core::text::{
    KeyNames, PluggedSpan, SpanDef, SpanKinds, SpanText, StyledSpan, TextPiece,
};

/// Registers the kinds of span this system draws.
pub fn spans(kinds: &mut SpanKinds) {
    kinds.add::<SpeakerName>("speaker_name");
    kinds.add::<Picture>("picture");
}

/// The name of whoever says a line, set in the accent of a spoken line.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SpeakerName(pub String);

impl SpanDef for SpeakerName {
    fn pieces(&self, _: &Content) -> Vec<TextPiece> {
        let name = StyledSpan::plain(self.0.clone())
            .lit(ink::DIALOGUE_NAME)
            .bold();
        vec![name.into()]
    }

    fn words(&self, _: &Content, _: Option<&KeyNames>) -> String {
        self.0.clone()
    }
}

impl From<SpeakerName> for SpanText {
    fn from(name: SpeakerName) -> SpanText {
        SpanText::Part(PluggedSpan::new(name))
    }
}

/// A picture set among the words of a line, as tall as its letters, which reads as nothing.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Picture(pub ImageRef);

impl SpanDef for Picture {
    fn pieces(&self, _: &Content) -> Vec<TextPiece> {
        vec![TextPiece::Image(self.0.path().into())]
    }

    fn words(&self, _: &Content, _: Option<&KeyNames>) -> String {
        String::new()
    }
}

impl From<Picture> for SpanText {
    fn from(picture: Picture) -> SpanText {
        SpanText::Part(PluggedSpan::new(picture))
    }
}
