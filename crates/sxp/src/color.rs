use std::io::{self, IsTerminal, Write};
use std::str::FromStr;

use termcolor::{Color, ColorSpec, StandardStream, WriteColor};

use crate::{Format, Sexp};

/// When to emit ANSI color escape sequences.
pub use termcolor::ColorChoice;

/// Resolves the color choice for stdout. Disables `Auto` when stdout
/// is not a terminal and respects `TERM` and `NO_COLOR`. Explicit
/// choices override the environment.
pub fn resolve(choice: ColorChoice) -> ColorChoice {
    match choice {
        ColorChoice::Auto if !io::stdout().is_terminal() => ColorChoice::Never,
        choice => choice,
    }
}

/// The color theme for S-expression output. By default strings print in
/// magenta, parentheses print dimmed, and atoms keep the terminal's default
/// foreground color.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Colors {
    pub(crate) atom: ColorSpec,
    pub(crate) string: ColorSpec,
    pub(crate) punct: ColorSpec,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            atom: ColorSpec::new().set_reset(false).clone(),
            string: ColorSpec::new()
                .set_fg(Some(Color::Magenta))
                .set_reset(false)
                .clone(),
            punct: ColorSpec::new().set_dimmed(true).set_reset(false).clone(),
        }
    }
}

impl Colors {
    /// Applies one ripgrep-style color specification. Types are `atom`,
    /// `string`, and `punct`. A specification is `TYPE:ATTRIBUTE:VALUE`, or
    /// `TYPE:none` to clear all styling for that type. Later specifications
    /// override earlier ones.
    pub fn apply(&mut self, setting: ColorSetting<ColorType>) {
        let spec = match setting.kind() {
            ColorType::Atom => &mut self.atom,
            ColorType::String => &mut self.string,
            ColorType::Punct => &mut self.punct,
        };
        setting.apply_to(spec);
    }
}

/// A colorable S-expression element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ColorType {
    Atom,
    String,
    Punct,
}

impl FromStr for ColorType {
    type Err = String;

    fn from_str(kind: &str) -> Result<Self, Self::Err> {
        match kind {
            "atom" => Ok(Self::Atom),
            "string" => Ok(Self::String),
            "punct" => Ok(Self::Punct),
            _ => Err(format!(
                "invalid color type {kind:?} (expected atom, string, or punct)"
            )),
        }
    }
}

/// A parsed ripgrep-style `ATTRIBUTE:VALUE` or `none` color setting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ColorAttribute {
    None,
    Foreground(Color),
    Background(Color),
    Bold(bool),
    Intense(bool),
    Underline(bool),
    Italic(bool),
}

impl FromStr for ColorAttribute {
    type Err = String;

    fn from_str(spec: &str) -> Result<Self, Self::Err> {
        if spec == "none" {
            return Ok(Self::None);
        }

        let invalid = || format!("invalid color spec {spec:?} (expected ATTRIBUTE:VALUE or none)");
        let (attribute, value) = spec.split_once(':').ok_or_else(invalid)?;
        match attribute {
            "fg" => Ok(Self::Foreground(
                value
                    .parse()
                    .map_err(|_| format!("invalid color {value:?}"))?,
            )),
            "bg" => Ok(Self::Background(
                value
                    .parse()
                    .map_err(|_| format!("invalid color {value:?}"))?,
            )),
            "style" => match value {
                "bold" => Ok(Self::Bold(true)),
                "nobold" => Ok(Self::Bold(false)),
                "intense" => Ok(Self::Intense(true)),
                "nointense" => Ok(Self::Intense(false)),
                "underline" => Ok(Self::Underline(true)),
                "nounderline" => Ok(Self::Underline(false)),
                "italic" => Ok(Self::Italic(true)),
                "noitalic" => Ok(Self::Italic(false)),
                _ => Err(format!("invalid style {value:?}")),
            },
            _ => Err(format!(
                "invalid color attribute {attribute:?} (expected fg, bg, or style)"
            )),
        }
    }
}

impl ColorAttribute {
    /// Applies this attribute to a terminal color specification.
    pub fn apply_to(&self, spec: &mut ColorSpec) {
        match self {
            Self::None => {
                spec.clear();
                return;
            }
            Self::Foreground(color) => {
                spec.set_fg(Some(*color));
            }
            Self::Background(color) => {
                spec.set_bg(Some(*color));
            }
            Self::Bold(value) => {
                spec.set_bold(*value);
            }
            Self::Intense(value) => {
                spec.set_intense(*value);
            }
            Self::Underline(value) => {
                spec.set_underline(*value);
            }
            Self::Italic(value) => {
                spec.set_italic(*value);
            }
        }
        spec.set_reset(false);
    }
}

/// A parsed ripgrep-style `TYPE:ATTRIBUTE:VALUE` color specification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColorSetting<T> {
    kind: T,
    attribute: ColorAttribute,
}

impl<T> FromStr for ColorSetting<T>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    type Err = String;

    fn from_str(spec: &str) -> Result<Self, Self::Err> {
        let invalid = || {
            format!("invalid color setting {spec:?} (expected TYPE:ATTRIBUTE:VALUE or TYPE:none)")
        };
        let (kind, value) = spec.split_once(':').ok_or_else(invalid)?;
        let kind = kind.parse().map_err(|error: T::Err| error.to_string())?;
        let attribute = value.parse()?;
        Ok(Self { kind, attribute })
    }
}

impl<T> ColorSetting<T> {
    /// Returns the type targeted by this color setting.
    pub fn kind(&self) -> &T {
        &self.kind
    }

    /// Applies this setting to a terminal color specification.
    pub fn apply_to(&self, spec: &mut ColorSpec) {
        self.attribute.apply_to(spec);
    }
}

/// Wraps `write` in the styling from `spec`.
pub fn styled(
    out: &mut dyn WriteColor,
    spec: Option<&ColorSpec>,
    write: impl FnOnce(&mut dyn WriteColor) -> io::Result<()>,
) -> io::Result<()> {
    match spec.filter(|spec| !spec.is_none()) {
        Some(spec) => {
            out.set_color(spec)?;
            write(&mut *out)?;
            out.reset()
        }
        None => write(out),
    }
}

/// Writes `sexp` to `out` in `format`, optionally colorized. Display, token,
/// and inspect formats are always plain for machine-readable output.
pub fn write(
    sexp: &Sexp,
    out: &mut dyn WriteColor,
    format: Format,
    colors: Option<&Colors>,
) -> io::Result<()> {
    match format {
        Format::Compact => sexp.fmt_compact(out, colors),
        Format::Minified => sexp.fmt_minified(out, colors),
        Format::Horizontal { width } => sexp.fmt_pretty(out, colors, 0, width),
        Format::Display => sexp.fmt_display(out),
        Format::Token => sexp.fmt_token(out),
        Format::Inspect => sexp.fmt_inspect(out),
        Format::Vertical => sexp.fmt_pretty(out, colors, 0, 0),
    }
}

/// Writes `sexp` to stdout, colorized according to `choice`. Display, token,
/// and inspect formats are always plain.
pub fn write_stdout(
    sexp: &Sexp,
    format: Format,
    colors: &Colors,
    choice: ColorChoice,
) -> io::Result<()> {
    let stdout = StandardStream::stdout(resolve(choice));
    let mut stream = stdout.lock();
    write(sexp, &mut stream, format, Some(colors))?;
    if !matches!(format, Format::Token | Format::Inspect) {
        stream.write_all(b"\n")?;
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::{ColorChoice, ColorSetting, Colors, Format, resolve, write};
    use crate::Sexp;
    use termcolor::{Ansi, ColorSpec, NoColor, WriteColor};

    fn rendered(spec: &ColorSpec) -> String {
        let mut buffer = Vec::new();
        let mut stream = Ansi::new(&mut buffer);
        stream.set_color(spec).unwrap();
        String::from_utf8(buffer).unwrap()
    }

    fn set_color(colors: &mut Colors, spec: &str) -> Result<(), String> {
        colors.apply(spec.parse::<ColorSetting<super::ColorType>>()?);
        Ok(())
    }

    #[test]
    fn parses_color_modes() {
        assert_eq!("auto".parse::<ColorChoice>().unwrap(), ColorChoice::Auto);
        assert_eq!(
            "always".parse::<ColorChoice>().unwrap(),
            ColorChoice::Always
        );
        assert_eq!("never".parse::<ColorChoice>().unwrap(), ColorChoice::Never);
        assert!("sometimes".parse::<ColorChoice>().is_err());
    }

    #[test]
    fn resolves_explicit_color_choices() {
        assert_eq!(resolve(ColorChoice::Always), ColorChoice::Always);
        assert_eq!(resolve(ColorChoice::Never), ColorChoice::Never);
    }

    #[test]
    fn defaults_print_dim_parentheses_and_magenta_strings() {
        let colors = Colors::default();
        assert_eq!(rendered(&colors.atom), "");
        assert_eq!(rendered(&colors.string), "\x1b[35m");
        assert_eq!(rendered(&colors.punct), "\x1b[2m");
    }

    #[test]
    fn parses_specifications() {
        let mut colors = Colors::default();

        set_color(&mut colors, "atom:fg:214").unwrap();
        assert_eq!(rendered(&colors.atom), "\x1b[38;5;214m");

        set_color(&mut colors, "string:none").unwrap();
        assert_eq!(rendered(&colors.string), "");

        set_color(&mut colors, "punct:style:bold").unwrap();
        set_color(&mut colors, "punct:style:intense").unwrap();
        set_color(&mut colors, "punct:style:italic").unwrap();
        assert_eq!(rendered(&colors.punct), "\x1b[1m\x1b[2m\x1b[3m");

        set_color(&mut colors, "string:bg:cyan").unwrap();
        set_color(&mut colors, "string:style:nobold").unwrap();
        set_color(&mut colors, "string:style:nointense").unwrap();
        set_color(&mut colors, "string:style:nounderline").unwrap();
        set_color(&mut colors, "string:style:noitalic").unwrap();
        assert_eq!(rendered(&colors.string), "\x1b[46m");

        set_color(&mut colors, "string:none").unwrap();
        assert_eq!(rendered(&colors.string), "");
    }

    #[test]
    fn rejects_invalid_specifications() {
        let mut colors = Colors::default();
        assert!(set_color(&mut colors, "atom").is_err());
        assert!(set_color(&mut colors, "atom:fg").is_err());
        assert!(set_color(&mut colors, "bogus:fg:red").is_err());
        assert!(set_color(&mut colors, "atom:weight:bold").is_err());
        assert!(set_color(&mut colors, "atom:fg:not-a-color").is_err());
        assert!(set_color(&mut colors, "atom:style:blink").is_err());
        assert!(set_color(&mut colors, "atom:style:blinking").is_err());
        assert!(set_color(&mut colors, "atom:style:bold,underline").is_err());
        assert!(set_color(&mut colors, "atom:fg:999").is_err());
        assert!(set_color(&mut colors, "atom:fg:bright-white").is_err());
    }

    #[test]
    fn parses_all_colors() {
        let mut colors = Colors::default();
        set_color(&mut colors, "atom:fg:0xF").unwrap();
        assert_eq!(rendered(&colors.atom), "\x1b[38;5;15m");
        set_color(&mut colors, "atom:bg:0,128,255").unwrap();
        assert_eq!(rendered(&colors.atom), "\x1b[38;5;15m\x1b[48;2;0;128;255m");
    }

    #[test]
    fn writes_colored_output() {
        let sexp = Sexp::list([Sexp::symbol("p"), Sexp::string("x")]);
        let mut buffer = Ansi::new(Vec::new());
        write(
            &sexp,
            &mut buffer,
            Format::Compact,
            Some(&Colors::default()),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(buffer.into_inner()).unwrap(),
            "\x1b[2m(\x1b[0mp \x1b[35m\"x\"\x1b[0m\x1b[2m)\x1b[0m"
        );
    }

    #[test]
    fn writes_plain_output_without_colors() {
        let sexp = Sexp::list([Sexp::symbol("p"), Sexp::string("x")]);
        let mut buffer = Ansi::new(Vec::new());
        write(&sexp, &mut buffer, Format::Compact, None).unwrap();
        assert_eq!(String::from_utf8(buffer.into_inner()).unwrap(), "(p \"x\")");
    }

    #[test]
    fn token_output_is_plain_even_with_colors_enabled() {
        let sexp = Sexp::list([Sexp::symbol("p"), Sexp::string("x")]);
        let mut buffer = Ansi::new(Vec::new());
        write(&sexp, &mut buffer, Format::Token, Some(&Colors::default())).unwrap();
        assert_eq!(
            String::from_utf8(buffer.into_inner()).unwrap(),
            "(\np\n\"x\"\n)\n"
        );
    }

    #[test]
    fn writes_colored_minified_output() {
        let sexp = Sexp::list([Sexp::symbol("a"), Sexp::string("b")]);
        let mut buffer = Ansi::new(Vec::new());
        write(
            &sexp,
            &mut buffer,
            Format::Minified,
            Some(&Colors::default()),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(buffer.into_inner()).unwrap(),
            "\x1b[2m(\x1b[0ma\x1b[35m\"b\"\x1b[0m\x1b[2m)\x1b[0m"
        );
    }

    #[test]
    fn minified_output_is_plain_without_colors() {
        let sexp = Sexp::list([Sexp::symbol("a"), Sexp::string("b")]);
        let mut buffer = Ansi::new(Vec::new());
        write(&sexp, &mut buffer, Format::Minified, None).unwrap();
        assert_eq!(String::from_utf8(buffer.into_inner()).unwrap(), "(a\"b\")");
    }

    #[test]
    fn writes_colored_pretty_output() {
        let sexp = Sexp::list([Sexp::symbol("p"), Sexp::string("x")]);
        let mut buffer = Ansi::new(Vec::new());
        write(
            &sexp,
            &mut buffer,
            Format::Vertical,
            Some(&Colors::default()),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(buffer.into_inner()).unwrap(),
            "\x1b[2m(\x1b[0mp\n  \x1b[35m\"x\"\x1b[0m\x1b[2m)\x1b[0m"
        );
    }

    #[test]
    fn omits_escape_sequences_for_cleared_styles() {
        let mut colors = Colors::default();
        set_color(&mut colors, "punct:none").unwrap();
        let sexp = Sexp::list([Sexp::symbol("p")]);
        let mut buffer = Ansi::new(Vec::new());
        write(&sexp, &mut buffer, Format::Compact, Some(&colors)).unwrap();
        assert_eq!(String::from_utf8(buffer.into_inner()).unwrap(), "(p)");
    }

    #[test]
    fn writes_plain_output_through_stripping_stream() {
        let sexp = Sexp::list([Sexp::symbol("p"), Sexp::string("x")]);
        let mut buffer = Vec::new();
        {
            let mut out = NoColor::new(&mut buffer);
            write(&sexp, &mut out, Format::Compact, Some(&Colors::default())).unwrap();
        }
        assert_eq!(String::from_utf8(buffer).unwrap(), "(p \"x\")");
    }
}
