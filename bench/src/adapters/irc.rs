//! IRC wire-format adapter (no per-message crypto).

use anyhow::{Context, Result};
use irc_proto::Message;

pub fn build(body: &str) -> Result<Message> {
    Message::new(
        Some("alice!user@example.org"),
        "PRIVMSG",
        vec!["#bench", body],
    )
    .context("irc message")
}

pub fn encode(message: &Message) -> String {
    message.to_string()
}

pub fn parse(line: &str) -> Result<Message> {
    line.parse().context("irc parse")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let body = super::super::super::body();
        let message = build(&body).expect("build");
        let line = encode(&message);
        let parsed = parse(&line).expect("parse");
        assert_eq!(parsed, message);
        assert!(line.contains(&body));
    }
}
