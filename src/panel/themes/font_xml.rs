use roxmltree::{Document, ParsingOptions};
use std::error::Error;

const MARKER: &str = "labwc-panel global font";

pub(super) fn update(
    xml: &str,
    family: &str,
    pixels: u32,
    slant: &str,
    weight: &str,
) -> Result<String, Box<dyn Error>> {
    let source = if xml.trim().is_empty() {
        "<labwc_config>\n</labwc_config>\n"
    } else {
        xml
    };
    let doc = Document::parse_with_options(
        source,
        ParsingOptions { allow_dtd: true, ..Default::default() },
    )?;
    let root = doc.root_element();
    if !root.has_tag_name("labwc_config") && !root.has_tag_name("openbox_config") {
        return Err("expected <labwc_config> or <openbox_config>".into());
    }
    let family = family.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let font = format!(
        "  <!-- {MARKER} -->\n  <theme>\n    <font>\n      <name>{family}</name>\n      <size>{pixels}</size>\n      <slant>{slant}</slant>\n      <weight>{weight}</weight>\n    </font>\n  </theme>\n"
    );
    let mut updated = source.to_owned();
    if let Some(marker) = root.children().find(|node| node.is_comment() && node.text().is_some_and(|s| s.trim() == MARKER)) {
        let theme = marker.next_siblings().skip(1).find(|node| !node.is_text())
            .filter(|node| node.has_tag_name("theme"))
            .ok_or("invalid managed font block in labwc configuration")?;
        // Reinsert at the end so explicit font rules entered later still get superseded.
        let end = theme.range().end;
        let end = end + usize::from(source.as_bytes().get(end) == Some(&b'\n'));
        let marker_offset = marker.range().start;
        let line_start = source[..marker_offset].rfind('\n').map_or(0, |i| i + 1);
        let start = if source[line_start..marker_offset].trim().is_empty() {
            line_start
        } else {
            marker_offset
        };
        updated.replace_range(start..end, "");
    }
    let root_end = root.range().end - (source.len() - updated.len());
    let name = root.tag_name().name();
    if updated[..root_end].ends_with("/>") {
        updated.replace_range(root_end - 2..root_end, &format!(">\n{font}</{name}>"));
    } else {
        let closing = updated[..root_end].rfind("</").ok_or("missing labwc closing tag")?;
        let leading_newline = if updated[..closing].ends_with('\n') { "" } else { "\n" };
        updated.insert_str(closing, &format!("{leading_newline}{font}"));
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_managed_fonts() {
        let old = "<labwc_config>\n <theme><font place=\"ActiveWindow\" size=\"10\" /></theme>\n <keyboard><default/></keyboard>\n</labwc_config>\n";
        let first = update(old, "A & B", 21, "italic", "semibold").unwrap();
        let second = update(&first, "C", 19, "normal", "bold").unwrap();
        assert!(second.contains("<keyboard><default/></keyboard>"));
        assert!(second.contains("place=\"ActiveWindow\" size=\"10\""));
        assert!(first.contains("<name>A &amp; B</name>"));
        assert!(second.contains("<size>19</size>"));
        assert_eq!(second.matches(MARKER).count(), 1);
        assert_eq!(update(&second, "C", 19, "normal", "bold").unwrap(), second);
        assert!(Document::parse(&update("<labwc_config/>", "Sans", 15, "normal", "normal").unwrap()).is_ok());
        assert!(update("<labwc_config>", "Sans", 15, "normal", "normal").is_err());
    }
}
