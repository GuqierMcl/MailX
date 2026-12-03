//! The profile an HTML-source signature is cleaned with: layout tags (tables,
//! `font`, `center`, …) and a passive inline-style vocabulary.
//!
//! This is deliberately separate from the mail reader's CSS rules
//! (`mail::render::css`): reading may position and float, a signature may not.
//! Values are tokenized with cssparser and rebuilt from known tokens, so
//! comments, escapes and malformed tails cannot smuggle a property through.

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserInput, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, ToCss, Token,
};

/// Tags a source signature may use on top of the composer's own allowlist.
pub(crate) const EXTRA_TAGS: &[&str] = &[
    "table", "thead", "tbody", "tfoot", "tr", "td", "th", "caption", "colgroup", "col", "hr",
    "small", "font", "center", "big", "sub", "sup", "pre",
];

/// Tags written without a closing tag.
pub(crate) const VOID_TAGS: &[&str] = &["br", "img", "hr", "col"];

/// Elements that may carry an inline `style` attribute. Tags are checked by
/// their canonical name, so `<b>`, `<i>` and `<del>` (rewritten to `strong`,
/// `em` and `s`) keep their style too.
pub(crate) const STYLE_TAGS: &[&str] = &[
    "div", "p", "h1", "h2", "h3", "span", "table", "td", "th", "tr", "strong", "em", "s", "u",
];

const MAX_STYLE_BYTES: usize = 8 * 1024;
const MAX_DEPTH: usize = 8;

/// Sanitizes one `style` attribute value. Returns the rebuilt declaration list,
/// or `None` when nothing usable survives.
pub(crate) fn style(value: &str) -> Option<String> {
    if value.len() > MAX_STYLE_BYTES {
        return None;
    }
    let mut input = ParserInput::new(value);
    let mut parser = Parser::new(&mut input);
    let mut rules = StyleRules;
    let declarations: Vec<String> = RuleBodyParser::new(&mut parser, &mut rules)
        .filter_map(Result::ok)
        .collect();
    (!declarations.is_empty()).then(|| declarations.join(";"))
}

struct StyleRules;

impl<'i> DeclarationParser<'i> for StyleRules {
    type Declaration = String;
    type Error = ();

    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _: &ParserState,
    ) -> Result<String, ParseError<'i, ()>> {
        let name = name.to_ascii_lowercase();
        if !property(&name) {
            return Err(input.new_custom_error(()));
        }
        let mut value = String::new();
        let mut valid = true;
        value_tokens(input, &mut value, &mut valid, 0, allows_negative(&name))?;
        let value = value.trim();
        if !valid || value.is_empty() {
            return Err(input.new_custom_error(()));
        }
        if name == "display" {
            // `none` and layout modes that hide or reflow the message are out;
            // tables and their rows/cells stay because signatures use them.
            let display = value.to_ascii_lowercase();
            if !matches!(
                display.as_str(),
                "block" | "inline" | "inline-block" | "table" | "table-row" | "table-cell"
            ) {
                return Err(input.new_custom_error(()));
            }
        }
        if name == "direction" {
            // Only the two plain directions; `unicode-bidi` is not allowed at
            // all, so text cannot be reordered with an override.
            let direction = value.to_ascii_lowercase();
            if !matches!(direction.as_str(), "ltr" | "rtl") {
                return Err(input.new_custom_error(()));
            }
        }
        Ok(format!("{name}:{value}"))
    }
}

impl<'i> AtRuleParser<'i> for StyleRules {
    type Prelude = ();
    type AtRule = String;
    type Error = ();

    fn rule_without_block(&mut self, _: (), _: &ParserState) -> Result<String, ()> {
        Err(())
    }
}

impl<'i> QualifiedRuleParser<'i> for StyleRules {
    type Prelude = ();
    type QualifiedRule = String;
    type Error = ();

    fn parse_block<'t>(
        &mut self,
        _: (),
        _: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<String, ParseError<'i, ()>> {
        while input.next().is_ok() {}
        Ok(String::new())
    }
}

impl<'i> RuleBodyItemParser<'i, String, ()> for StyleRules {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false
    }
}

/// Properties a signature may set. Layout that moves an element over the
/// message, hides it, or loads a resource is absent by construction.
fn property(name: &str) -> bool {
    name.len() <= 64
        && (matches!(
            name,
            "color"
                | "background-color"
                | "font-family"
                | "font-size"
                | "font-weight"
                | "font-style"
                | "font-variant"
                | "line-height"
                | "letter-spacing"
                | "word-spacing"
                | "text-align"
                | "text-decoration"
                | "text-indent"
                | "text-transform"
                | "white-space"
                | "word-break"
                | "overflow-wrap"
                | "vertical-align"
                | "width"
                | "height"
                | "min-width"
                | "max-width"
                | "min-height"
                | "max-height"
                | "border"
                | "border-color"
                | "border-style"
                | "border-width"
                | "border-collapse"
                | "border-spacing"
                | "border-radius"
                | "table-layout"
                | "list-style-type"
                | "list-style-position"
                | "direction"
                | "display"
        ) || name == "margin"
            || name.starts_with("margin-")
            || name == "padding"
            || name.starts_with("padding-")
            || (name.starts_with("border-") && !name.starts_with("border-image")))
}

/// Functions with no way to fetch a resource or reach outside the value.
const FUNCTIONS: &[&str] = &[
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "calc",
    "min",
    "max",
    "clamp",
    "linear-gradient",
    "repeating-linear-gradient",
    "radial-gradient",
    "repeating-radial-gradient",
    "conic-gradient",
    "repeating-conic-gradient",
];

/// Negative lengths are only harmless between glyphs.
fn allows_negative(name: &str) -> bool {
    matches!(name, "letter-spacing" | "word-spacing")
}

fn value_tokens<'i>(
    input: &mut Parser<'i, '_>,
    output: &mut String,
    valid: &mut bool,
    depth: usize,
    allow_negative: bool,
) -> Result<(), ParseError<'i, ()>> {
    if depth > MAX_DEPTH {
        return Err(input.new_custom_error(()));
    }
    while !input.is_exhausted() {
        let token = input.next_including_whitespace_and_comments()?.clone();
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) => output.push(' '),
            Token::Ident(ref ident) => {
                if matches!(
                    ident.to_ascii_lowercase().as_str(),
                    "expression" | "behavior" | "-moz-binding"
                ) {
                    *valid = false;
                }
                output.push_str(&token.to_css_string());
            }
            Token::Hash(_) | Token::IDHash(_) => {
                output.push_str(&token.to_css_string());
            }
            Token::Number { value, .. } => {
                // Negative lengths on layout properties move content over the
                // message; only spacing between glyphs may go negative.
                if !value.is_finite()
                    || value.abs() > 1_000_000.0
                    || (!allow_negative && value < 0.0)
                {
                    *valid = false;
                }
                output.push_str(&token.to_css_string());
            }
            Token::Percentage { unit_value, .. } => {
                // 1000% is already far past anything a signature needs.
                if !unit_value.is_finite()
                    || unit_value.abs() > 10.0
                    || (!allow_negative && unit_value < 0.0)
                {
                    *valid = false;
                }
                output.push_str(&token.to_css_string());
            }
            Token::Dimension {
                value, ref unit, ..
            } => {
                if (!allow_negative && value < 0.0) || !dimension_ok(value, unit) {
                    *valid = false;
                }
                output.push_str(&token.to_css_string());
            }
            Token::QuotedString(ref value) => {
                // Font names only; a quote is never allowed to open a URL.
                if value
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || ch.is_whitespace() || matches!(ch, '-' | '_'))
                {
                    output.push_str(&token.to_css_string());
                } else {
                    *valid = false;
                }
            }
            Token::Delim('!') if depth == 0 => {
                // Generators often write `!important`. The priority is
                // dropped and the value kept; only a trailing one is accepted.
                let important = input.next().is_ok_and(|next| {
                    matches!(next, Token::Ident(ident) if ident.eq_ignore_ascii_case("important"))
                });
                if !important || !input.is_exhausted() {
                    *valid = false;
                }
            }
            Token::Comma | Token::Delim('/' | '+' | '-' | '*' | '.') => {
                output.push_str(&token.to_css_string());
            }
            Token::ParenthesisBlock => {
                output.push('(');
                input.parse_nested_block(|inner| {
                    value_tokens(inner, output, valid, depth + 1, allow_negative)
                })?;
                output.push(')');
            }
            Token::Function(ref name) => {
                let name = name.to_ascii_lowercase();
                if FUNCTIONS.contains(&name.as_str()) {
                    output.push_str(&format!("{name}("));
                    input.parse_nested_block(|inner| {
                        value_tokens(inner, output, valid, depth + 1, allow_negative)
                    })?;
                    output.push(')');
                } else {
                    // `url()`, `image-set()`, `var()` and everything unknown.
                    *valid = false;
                    input.parse_nested_block(|inner| -> Result<(), ParseError<'i, ()>> {
                        while inner.next().is_ok() {}
                        Ok(())
                    })?;
                }
            }
            Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                *valid = false;
                input.parse_nested_block(|inner| -> Result<(), ParseError<'i, ()>> {
                    while inner.next().is_ok() {}
                    Ok(())
                })?;
            }
            _ => *valid = false,
        }
    }
    Ok(())
}

/// Caps absolute lengths so a signature cannot claim absurd dimensions.
fn dimension_ok(value: f32, unit: &str) -> bool {
    if !value.is_finite() {
        return false;
    }
    let magnitude = value.abs();
    match unit.to_ascii_lowercase().as_str() {
        "px" => magnitude <= 4096.0,
        "pt" | "pc" => magnitude <= 2000.0,
        "em" | "rem" | "ex" | "ch" => magnitude <= 500.0,
        "in" | "cm" | "mm" | "q" => magnitude <= 100.0,
        // Gradient angles and turns.
        "deg" | "grad" | "rad" | "turn" => magnitude <= 3600.0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_declarations_survive_and_are_rebuilt() {
        for (input, expected) in [
            ("color:#333", "color:#333"),
            (
                "font-family:'Helvetica Neue',Arial",
                "font-family:\"Helvetica Neue\",Arial",
            ),
            ("padding: 0 0 0 12px", "padding:0 0 0 12px"),
            ("border-top:1px solid #ccc", "border-top:1px solid #ccc"),
            ("display:table-cell", "display:table-cell"),
            (
                "background-color:rgb(255, 255, 255)",
                "background-color:rgb(255, 255, 255)",
            ),
            ("width:calc(100% - 20px)", "width:calc(100% - 20px)"),
            ("text-decoration:none", "text-decoration:none"),
            ("color:red !important", "color:red"),
            ("color:red!important", "color:red"),
            ("margin: 0 ! IMPORTANT", "margin:0"),
            ("color:#333 !important;padding:0", "color:#333;padding:0"),
            ("direction:rtl", "direction:rtl"),
            ("direction:LTR", "direction:LTR"),
            ("letter-spacing:-0.2px", "letter-spacing:-0.2px"),
        ] {
            assert_eq!(style(input).as_deref(), Some(expected), "{input}");
        }
        assert_eq!(style(""), None);
        assert_eq!(style(" /* nothing */ "), None);
    }

    #[test]
    fn layout_hiding_and_resource_properties_are_dropped() {
        for input in [
            "position:absolute",
            "position: fixed",
            "z-index:9999",
            "float:left",
            "opacity:0",
            "visibility:hidden",
            "display:none",
            "display:flex",
            "background-image:url(https://tracker.example/p.gif)",
            "background:url('x')",
            "content:'x'",
            "cursor:pointer",
            "filter:blur(2px)",
            "transform:scale(2)",
            "overflow:hidden",
            "width:999999px",
            "font-family:url(https://x)",
            "width:expression(alert(1))",
            "color:var(--x)",
            "unicode-bidi:bidi-override",
            "unicode-bidi:isolate",
            "direction:inherit",
            "direction:foo",
            "margin-top:-3000px",
            "margin:0 -10px",
            "padding-left:-20px",
            "vertical-align:-10px",
            "color:red !important extra",
            "color:red !foo",
            "position:absolute !important",
        ] {
            assert_eq!(style(input), None, "{input}");
        }
        // A hostile sibling declaration does not take the safe one with it.
        assert_eq!(
            style("color:red;position:absolute").as_deref(),
            Some("color:red")
        );
        assert_eq!(
            style("margin:0;background-image:url(x)").as_deref(),
            Some("margin:0")
        );
    }

    #[test]
    fn comments_and_escapes_cannot_smuggle_properties() {
        assert_eq!(style("color:red/*}*/").as_deref(), Some("color:red"));
        assert_eq!(style("pos\\69tion:absolute"), None);
        assert_eq!(style("col\\6f r:red").as_deref(), Some("color:red"));
        assert_eq!(style("color:red}body{display:none"), None);
    }
}
