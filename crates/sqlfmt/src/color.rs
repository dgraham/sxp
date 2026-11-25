use std::error::Error;
use std::str::FromStr;

use pg_query::protobuf::{KeywordKind, Token};
use sxp::color::{ColorSetting, styled};
use termcolor::{Color, ColorSpec, WriteColor};

#[derive(Clone, Debug)]
pub(super) struct Colors {
    keyword: ColorSpec,
    string: ColorSpec,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            keyword: ColorSpec::new().set_bold(true).set_reset(false).clone(),
            string: ColorSpec::new()
                .set_fg(Some(Color::Magenta))
                .set_reset(false)
                .clone(),
        }
    }
}

impl Colors {
    pub(super) fn apply(&mut self, setting: ColorSetting<ColorType>) {
        let spec = match setting.kind() {
            ColorType::Keyword => &mut self.keyword,
            ColorType::String => &mut self.string,
        };

        setting.apply_to(spec);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ColorType {
    Keyword,
    String,
}

impl FromStr for ColorType {
    type Err = String;

    fn from_str(kind: &str) -> Result<Self, Self::Err> {
        match kind {
            "keyword" => Ok(Self::Keyword),
            "string" => Ok(Self::String),
            _ => Err(format!(
                "invalid color type {kind:?} (expected keyword or string)"
            )),
        }
    }
}

pub(super) fn write_sql(
    sql: &str,
    out: &mut dyn WriteColor,
    colors: &Colors,
) -> Result<(), Box<dyn Error>> {
    let mut cursor = 0usize;
    for token in pg_query::scan_tokens(sql)? {
        let start = usize::try_from(token.start)?;
        let end = usize::try_from(token.end)?;
        out.write_all(&sql.as_bytes()[cursor..start])?;
        let style = if token.keyword_kind() != KeywordKind::NoKeyword {
            Some(&colors.keyword)
        } else if matches!(
            token.token(),
            Token::Sconst | Token::Usconst | Token::Bconst | Token::Xconst
        ) {
            Some(&colors.string)
        } else {
            None
        };

        if let Some(style) = style {
            styled(out, Some(style), |out| {
                out.write_all(&sql.as_bytes()[start..end])
            })?;
        } else {
            out.write_all(&sql.as_bytes()[start..end])?;
        }
        cursor = end;
    }
    out.write_all(&sql.as_bytes()[cursor..])?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use termcolor::Ansi;

    #[test]
    fn colors_keywords_bold_and_strings_magenta() {
        let mut out = Ansi::new(Vec::new());
        write_sql("select 'active'", &mut out, &Colors::default()).unwrap();

        assert_eq!(
            String::from_utf8(out.into_inner()).unwrap(),
            "\x1b[1mselect\x1b[0m \x1b[35m'active'\x1b[0m"
        );
    }

    #[test]
    fn supports_color_overrides() {
        let mut colors = Colors::default();
        colors.apply("keyword:fg:12".parse().unwrap());

        let mut out = Ansi::new(Vec::new());
        write_sql("select 1", &mut out, &colors).unwrap();
        assert_eq!(
            String::from_utf8(out.into_inner()).unwrap(),
            "\x1b[1m\x1b[38;5;12mselect\x1b[0m 1"
        );
    }
}
