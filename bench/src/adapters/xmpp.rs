//! XMPP stanza serialization adapter using minidom (no per-message crypto).

use anyhow::{Context, Result};
use minidom::rxml::NcName;
use minidom::Element;

const NS: &str = "jabber:client";

fn name(value: &str) -> NcName {
    NcName::try_from(value).expect("valid XML attribute name")
}

pub fn build(body: &str) -> Element {
    let body = Element::builder("body", NS).append(body.to_owned()).build();
    Element::builder("message", NS)
        .attr(name("from"), "alice@example.org/desktop")
        .attr(name("to"), "bench@example.org")
        .attr(name("type"), "chat")
        .append(body)
        .build()
}

pub fn encode(element: &Element) -> Result<String> {
    let mut bytes = Vec::new();
    element.write_to(&mut bytes).context("xmpp serialize")?;
    String::from_utf8(bytes).context("xmpp serialized xml is not UTF-8")
}

pub fn parse(xml: &str) -> Result<Element> {
    xml.parse().context("xmpp parse")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let body = super::super::super::body();
        let stanza = build(&body);
        let xml = encode(&stanza).expect("serialize");
        let parsed = parse(&xml).expect("parse");
        assert_eq!(parsed, stanza);
        assert!(xml.contains(&body));
    }
}
