use std::borrow::Cow;
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::num::NonZeroUsize;
use std::ops::{Deref, Range};
use std::str::FromStr;

use pg_query::protobuf as pg;
use pretty::RcDoc;

type Doc<'a> = RcDoc<'a, ()>;
type TokenRange = Range<usize>;

/// Formatting settings used by [`SqlFormatter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatOptions {
    width: usize,
    uppercase: bool,
    preserve_comments: bool,
    layout: FormatLayout,
}

/// SQL output layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormatLayout {
    /// Pretty-print statements across multiple lines.
    #[default]
    Pretty,
    /// Format each statement on one line.
    Compact,
}

/// Returned when a format layout name is not `pretty` or `compact`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormatLayoutParseError {
    text: String,
}

impl Display for FormatLayoutParseError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid format layout {:?}: expected pretty or compact",
            self.text
        )
    }
}

impl Error for FormatLayoutParseError {}

impl Display for FormatLayout {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Pretty => "pretty",
            Self::Compact => "compact",
        })
    }
}

impl FromStr for FormatLayout {
    type Err = FormatLayoutParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "pretty" => Ok(Self::Pretty),
            "compact" => Ok(Self::Compact),
            _ => Err(FormatLayoutParseError {
                text: text.to_owned(),
            }),
        }
    }
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            width: 80,
            uppercase: false,
            preserve_comments: false,
            layout: FormatLayout::Pretty,
        }
    }
}

impl FormatOptions {
    /// Sets the maximum line width used for pretty output.
    pub fn width(mut self, width: usize) -> Self {
        self.width = width;
        self
    }

    /// Sets whether SQL keywords are uppercased.
    pub fn uppercase(mut self, uppercase: bool) -> Self {
        self.uppercase = uppercase;
        self
    }

    /// Sets whether comments are retained in the formatted output.
    pub fn preserve_comments(mut self, preserve_comments: bool) -> Self {
        self.preserve_comments = preserve_comments;
        self
    }

    /// Sets the SQL output layout.
    pub fn layout(mut self, layout: FormatLayout) -> Self {
        self.layout = layout;
        self
    }

    /// Sets compact, one-line-per-statement output.
    pub fn compact(mut self) -> Self {
        self.layout = FormatLayout::Compact;
        self
    }

    /// Sets pretty, multi-line output.
    pub fn pretty(mut self) -> Self {
        self.layout = FormatLayout::Pretty;
        self
    }
}

/// Formats SQL using reusable configuration.
#[derive(Clone, Copy, Debug, Default)]
pub struct SqlFormatter {
    options: FormatOptions,
}

impl SqlFormatter {
    /// Creates a formatter with default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a formatter with the given options.
    pub fn with_options(options: FormatOptions) -> Self {
        Self { options }
    }

    /// Formats SQL according to the configured options.
    pub fn format(&self, input: &str) -> Result<String, Box<dyn Error>> {
        match self.options.layout {
            FormatLayout::Compact => self.format_compact(input),
            FormatLayout::Pretty => self.format_pretty(input),
        }
    }

    fn format_pretty(&self, input: &str) -> Result<String, Box<dyn Error>> {
        let (scanned_tokens, statement_ranges) = scan_statements(input)?;
        if statement_ranges.is_empty() {
            return Ok(String::new());
        }

        let (tokens, ranges) = tokenize_statements(
            input,
            &scanned_tokens,
            &statement_ranges,
            self.options.uppercase,
            self.options.preserve_comments,
        )?;
        let docs = ranges
            .into_iter()
            .map(|range| format_statement(&tokens[range]))
            .collect::<Vec<_>>();
        if docs.is_empty() {
            return Ok(String::new());
        }

        let separator = RcDoc::hardline().append(RcDoc::hardline());
        let document = RcDoc::intersperse(docs, separator).append(RcDoc::hardline());
        let mut output = Vec::new();
        document.render(self.options.width, &mut output)?;
        Ok(String::from_utf8(output)?)
    }

    fn format_compact(&self, input: &str) -> Result<String, Box<dyn Error>> {
        let (scanned_tokens, statement_ranges) = scan_statements(input)?;
        let mut formatted_ranges = Vec::new();
        for range in statement_ranges {
            let has_code = scanned_tokens[range.clone()].iter().try_fold(
                false,
                |has_code, token| -> Result<_, Box<dyn Error>> {
                    let start = usize::try_from(token.start)?;
                    let end = usize::try_from(token.end)?;
                    let text = &input[start..end];
                    Ok(has_code || (!text.starts_with("--") && !text.starts_with("/*")))
                },
            )?;
            if self.options.preserve_comments || has_code {
                formatted_ranges.push(range);
            }
        }
        if formatted_ranges.is_empty() {
            return Ok(String::new());
        }

        let mut output = String::with_capacity(input.len());
        for (index, range) in formatted_ranges.iter().enumerate() {
            if index > 0 {
                output.push('\n');
            }
            compact_statement(
                input,
                &scanned_tokens[range.clone()],
                self.options.uppercase,
                self.options.preserve_comments,
                &mut output,
            )?;
        }
        output.push('\n');
        Ok(output)
    }
}

#[derive(Clone)]
struct Token<'a> {
    text: Cow<'a, str>,
    matching_delimiter: Option<NonZeroUsize>,
    matching_case_end: Option<NonZeroUsize>,
    relation_column_list: bool,
}

impl<'a> Token<'a> {
    fn doc(&self) -> Doc<'a> {
        match &self.text {
            Cow::Borrowed(text) => RcDoc::text(*text),
            Cow::Owned(text) => RcDoc::text(text.clone()),
        }
    }
}

impl Deref for Token<'_> {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.text.as_ref()
    }
}

impl PartialEq<str> for Token<'_> {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Token<'_> {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

fn scan_statements(input: &str) -> Result<(Vec<pg::ScanToken>, Vec<TokenRange>), Box<dyn Error>> {
    let statements = pg_query::split_with_parser(input)?
        .into_iter()
        .filter(|statement| !statement.trim().is_empty())
        .collect::<Vec<_>>();
    if statements.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }

    let scanned_tokens = pg_query::scan_tokens(input)?;
    let statement_ranges = statement_token_ranges(input, &statements, &scanned_tokens)?;
    Ok((scanned_tokens, statement_ranges))
}

fn format_statement<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    if tokens
        .first()
        .is_some_and(|token| is_word(token, "select") || is_word(token, "with"))
    {
        format_query(tokens)
    } else if tokens.first().is_some_and(|token| is_word(token, "delete")) {
        format_delete(tokens)
    } else if tokens.first().is_some_and(|token| is_word(token, "update")) {
        if let Some(update) = format_update(tokens) {
            update
        } else {
            format_generic_statement(tokens)
        }
    } else if tokens.first().is_some_and(|token| is_word(token, "insert")) {
        if let Some(insert) = format_insert(tokens) {
            insert
        } else {
            format_generic_statement(tokens)
        }
    } else if tokens.first().is_some_and(|token| is_word(token, "create")) {
        if let Some(routine_index) = create_routine_index(tokens) {
            format_create_routine(tokens, routine_index)
                .unwrap_or_else(|| format_generic_statement(tokens))
        } else if let Some(query) = format_query_with_prefix(tokens) {
            query
        } else {
            format_generic_statement(tokens)
        }
    } else if tokens
        .first()
        .is_some_and(|token| is_word(token, "prepare"))
    {
        format_query_with_prefix(tokens).unwrap_or_else(|| format_generic_statement(tokens))
    } else {
        format_generic_statement(tokens)
    }
}

fn create_routine_index(tokens: &[Token<'_>]) -> Option<usize> {
    let routine_index = if tokens.get(1).is_some_and(|token| is_word(token, "or"))
        && tokens.get(2).is_some_and(|token| is_word(token, "replace"))
    {
        3
    } else {
        1
    };
    tokens.get(routine_index).and_then(|token| {
        (is_word(token, "function") || is_word(token, "procedure")).then_some(routine_index)
    })
}

fn format_query_with_prefix<'a>(tokens: &[Token<'a>]) -> Option<Doc<'a>> {
    let as_index = find_top_level(tokens, 1, "as")?;
    if !tokens
        .get(as_index + 1)
        .is_some_and(|token| is_word(token, "select") || is_word(token, "with"))
    {
        return None;
    }

    let (query, suffix) = split_query_suffix(&tokens[as_index + 1..]);
    let mut lines = vec![sql_doc(&tokens[..=as_index])];
    lines.extend(format_query_lines(query));
    if !suffix.is_empty() {
        lines.push(sql_doc(suffix));
    }
    Some(RcDoc::intersperse(lines, RcDoc::hardline()).append(RcDoc::text(";")))
}

fn split_query_suffix<'s, 'a>(tokens: &'s [Token<'a>]) -> (&'s [Token<'a>], &'s [Token<'a>]) {
    for index in (0..tokens.len()).rev() {
        if index + 2 < tokens.len()
            && is_word(&tokens[index], "with")
            && ((is_word(&tokens[index + 1], "no") && is_word(&tokens[index + 2], "data"))
                || (is_word(&tokens[index + 1], "check") && is_word(&tokens[index + 2], "option")))
        {
            return (&tokens[..index], &tokens[index..]);
        }
    }
    (tokens, &[])
}

fn format_query<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    query_doc(tokens).append(RcDoc::text(";"))
}

fn format_generic_statement<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    let clauses = clause_starts(tokens);
    let mut lines = vec![sql_doc_body(
        &tokens[..clauses.first().map_or(tokens.len(), |(start, _)| *start)],
    )];

    for (index, (start, keyword_len)) in clauses.iter().enumerate() {
        let end = clauses
            .get(index + 1)
            .map_or(tokens.len(), |(next_start, _)| *next_start);
        lines.extend(format_clause(&tokens[*start..end], *keyword_len));
    }

    RcDoc::intersperse(lines, RcDoc::hardline()).append(RcDoc::text(";"))
}

fn format_clause<'a>(clause: &[Token<'a>], keyword_len: usize) -> Vec<Doc<'a>> {
    if is_word(&clause[0], "from") || is_word(&clause[0], "using") {
        format_from_clause(clause)
    } else if is_word(&clause[0], "where") {
        format_where_clause(clause)
    } else if is_word(&clause[0], "group") || is_word(&clause[0], "order") {
        vec![format_value_clause(clause, keyword_len)]
    } else {
        vec![sql_doc_body(clause)]
    }
}

fn format_delete<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    let using_index = find_top_level(tokens, 1, "using");
    let where_index = find_top_level(tokens, 1, "where");
    let returning_index = find_top_level(tokens, 1, "returning");
    let header_end = using_index
        .into_iter()
        .chain(where_index)
        .chain(returning_index)
        .min()
        .unwrap_or(tokens.len());
    let mut lines = vec![sql_doc_body(&tokens[..header_end])];

    if let Some(using_index) = using_index {
        let using_end = where_index
            .into_iter()
            .chain(returning_index)
            .filter(|clause_index| *clause_index > using_index)
            .min()
            .unwrap_or(tokens.len());
        lines.extend(format_from_clause(&tokens[using_index..using_end]));
    }
    if let Some(where_index) = where_index {
        let where_end = returning_index
            .filter(|returning_index| *returning_index > where_index)
            .unwrap_or(tokens.len());
        lines.extend(format_where_clause(&tokens[where_index..where_end]));
    }
    if let Some(returning_index) = returning_index {
        lines.push(sql_doc_body(&tokens[returning_index..]));
    }

    RcDoc::intersperse(lines, RcDoc::hardline()).append(RcDoc::text(";"))
}

fn format_update<'a>(tokens: &[Token<'a>]) -> Option<Doc<'a>> {
    let set_index = find_top_level(tokens, 1, "set")?;
    let from_index = find_top_level(tokens, set_index + 1, "from");
    let where_index = find_top_level(tokens, set_index + 1, "where");
    let returning_index = find_top_level(tokens, set_index + 1, "returning");
    let set_end = [from_index, where_index, returning_index]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(tokens.len());
    let mut lines = vec![
        sql_doc_body(&tokens[..set_index]),
        format_value_clause(&tokens[set_index..set_end], 1),
    ];

    if let Some(from_index) = from_index {
        let from_end = [where_index, returning_index]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(tokens.len());
        lines.extend(format_from_clause(&tokens[from_index..from_end]));
    }
    if let Some(where_index) = where_index {
        let where_end = returning_index.unwrap_or(tokens.len());
        lines.extend(format_where_clause(&tokens[where_index..where_end]));
    }
    if let Some(returning_index) = returning_index {
        lines.push(sql_doc_body(&tokens[returning_index..]));
    }

    Some(RcDoc::intersperse(lines, RcDoc::hardline()).append(RcDoc::text(";")))
}

fn format_insert<'a>(tokens: &[Token<'a>]) -> Option<Doc<'a>> {
    let into_index = find_top_level(tokens, 1, "into")?;
    let values_index = find_top_level(tokens, into_index + 1, "values");
    let select_index = find_top_level(tokens, into_index + 1, "select");
    let source_index = [values_index, select_index].into_iter().flatten().min()?;
    let conflict_index = find_on_conflict(tokens, source_index + 1);
    let returning_index = find_top_level(tokens, source_index + 1, "returning");
    let source_end = [conflict_index, returning_index]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(tokens.len());
    let mut lines = vec![sql_doc_body(&tokens[..source_index])];

    if Some(source_index) == values_index {
        lines.push(format_values_clause(&tokens[source_index..source_end])?);
    } else {
        lines.extend(format_query_lines(&tokens[source_index..source_end]));
    }

    if let Some(conflict_index) = conflict_index {
        let conflict_end = returning_index
            .filter(|returning_index| *returning_index > conflict_index)
            .unwrap_or(tokens.len());
        lines.push(sql_doc_body(&tokens[conflict_index..conflict_end]));
    }
    if let Some(returning_index) = returning_index {
        lines.push(sql_doc_body(&tokens[returning_index..]));
    }

    Some(RcDoc::intersperse(lines, RcDoc::hardline()).append(RcDoc::text(";")))
}

fn format_create_routine<'a>(tokens: &[Token<'a>], routine_index: usize) -> Option<Doc<'a>> {
    let function_index = is_word(&tokens[routine_index], "function").then_some(routine_index);
    let returns_index = if let Some(index) = function_index {
        Some(find_top_level(tokens, index + 1, "returns")?)
    } else {
        None
    };
    let language_start = returns_index.map_or(routine_index + 1, |index| index + 1);
    let language_index = find_top_level(tokens, language_start, "language")?;

    let header_end = returns_index.unwrap_or(language_index);
    let mut lines = vec![sql_doc_body(&tokens[..header_end])];
    if let Some(returns_index) = returns_index {
        lines.push(format_returns_clause(
            &tokens[returns_index..language_index],
        ));
    }
    if let Some(begin_atomic) = find_begin_atomic(tokens, language_index + 1) {
        let body_end = find_atomic_body_end(tokens, begin_atomic)?;
        lines.push(sql_doc_body(&tokens[language_index..begin_atomic]));
        lines.push(format_atomic_body(tokens, begin_atomic, body_end)?);
    } else {
        let as_index = find_top_level(tokens, language_index + 1, "as")?;
        lines.extend([
            sql_doc_body(&tokens[language_index..as_index]),
            sql_doc_body(&tokens[as_index..]),
        ]);
    }
    Some(RcDoc::intersperse(lines, RcDoc::hardline()).append(RcDoc::text(";")))
}

fn find_begin_atomic(tokens: &[Token<'_>], from: usize) -> Option<usize> {
    let mut index = from;
    while index + 1 < tokens.len() {
        if is_word(&tokens[index], "begin") && is_word(&tokens[index + 1], "atomic") {
            return Some(index);
        }
        index = matching_delimiter(tokens, index).map_or(index + 1, |close| close + 1);
    }
    None
}

fn find_atomic_body_end(tokens: &[Token<'_>], begin_atomic: usize) -> Option<usize> {
    let mut index = begin_atomic + 2;
    while index < tokens.len() {
        if is_word(&tokens[index], "case")
            && let Some(case_end) = matching_end(tokens, index)
        {
            index = case_end + 1;
        } else if is_word(&tokens[index], "end") {
            return Some(index);
        } else {
            index += 1;
        }
    }
    None
}

fn format_atomic_body<'a>(
    tokens: &[Token<'a>],
    begin_atomic: usize,
    body_end: usize,
) -> Option<Doc<'a>> {
    let statements = split_top_level(&tokens[begin_atomic + 2..body_end], ";")
        .into_iter()
        .filter(|statement| !statement.is_empty())
        .map(format_atomic_statement)
        .collect::<Vec<_>>();
    if statements.is_empty() {
        return None;
    }

    let body = RcDoc::intersperse(statements, RcDoc::hardline());
    Some(
        tokens[begin_atomic]
            .doc()
            .append(RcDoc::text(" "))
            .append(tokens[begin_atomic + 1].doc())
            .append(RcDoc::hardline().append(body).nest(2))
            .append(RcDoc::hardline())
            .append(tokens[body_end].doc()),
    )
}

fn format_atomic_statement<'a>(statement: &[Token<'a>]) -> Doc<'a> {
    let mut tokens = statement.to_vec();
    for token in &mut tokens {
        token.matching_delimiter = None;
        token.matching_case_end = None;
        token.relation_column_list = false;
    }
    annotate_tokens(&mut tokens);
    mark_relation_column_lists(&mut tokens);
    format_statement(&tokens)
}

fn format_returns_clause<'a>(clause: &[Token<'a>]) -> Doc<'a> {
    let Some(open) = clause.iter().position(|token| token == "(") else {
        return sql_doc_body(clause);
    };
    if !clause.get(1).is_some_and(|token| is_word(token, "table")) {
        return sql_doc_body(clause);
    }
    let Some(close) = matching_paren(clause, open) else {
        return sql_doc_body(clause);
    };
    let columns = split_top_level(&clause[open + 1..close], ",");
    let column_docs = RcDoc::intersperse(
        columns.iter().map(|column| sql_doc_body(column)),
        RcDoc::text(",").append(RcDoc::hardline()),
    );
    sql_doc_body(&clause[..open])
        .append(RcDoc::text(" "))
        .append(
            RcDoc::text("(")
                .append(RcDoc::hardline().append(column_docs).nest(2))
                .append(RcDoc::hardline())
                .append(RcDoc::text(")")),
        )
}

fn find_on_conflict(tokens: &[Token<'_>], from: usize) -> Option<usize> {
    let mut index = from;
    while index + 1 < tokens.len() {
        if tokens[index] == "on" && is_word(&tokens[index + 1], "conflict") {
            return Some(index);
        }
        if let Some(close) = matching_delimiter(tokens, index) {
            index = close + 1;
        } else {
            index += 1;
        }
    }
    None
}

fn format_values_clause<'a>(clause: &[Token<'a>]) -> Option<Doc<'a>> {
    if !clause.first().is_some_and(|token| is_word(token, "values")) {
        return None;
    }

    let mut rows = Vec::new();
    let mut index = 1;
    while index < clause.len() {
        if !rows.is_empty() {
            if clause.get(index).is_none_or(|token| token != ",") {
                return None;
            }
            index += 1;
        }
        if clause.get(index).is_none_or(|token| token != "(") {
            return None;
        }
        let close = matching_paren(clause, index)?;
        rows.push(parenthesized_list_doc(clause, index, close));
        index = close + 1;
    }
    if rows.len() == 1 {
        let row = rows.pop()?;
        return Some(clause[0].doc().append(RcDoc::text(" ")).append(row));
    }

    let mut rows = rows.into_iter();
    let first = rows.next()?;
    Some(
        clause[0].doc().append(
            RcDoc::hardline()
                .append(RcDoc::intersperse(
                    std::iter::once(first).chain(rows),
                    RcDoc::text(",").append(RcDoc::hardline()),
                ))
                .nest(2),
        ),
    )
}

fn compact_statement(
    input: &str,
    tokens: &[pg::ScanToken],
    uppercase: bool,
    preserve_comments: bool,
    output: &mut String,
) -> Result<(), Box<dyn Error>> {
    let statement_start =
        usize::try_from(tokens.first().ok_or("empty statement token range")?.start)?;
    let statement_end = usize::try_from(tokens.last().ok_or("empty statement token range")?.end)?;
    let output_start = output.len();
    let mut cursor = statement_start;
    let mut previous: Option<&str> = None;

    for token in tokens {
        let start = usize::try_from(token.start)?;
        let end = usize::try_from(token.end)?;
        if preserve_comments {
            append_comments(&input[cursor..start], output);
        }

        let raw = &input[start..end];
        if raw.starts_with("--") || raw.starts_with("/*") {
            if preserve_comments {
                append_comment(raw, output);
                previous = None;
            }
            cursor = end;
            continue;
        }
        let text = match token.keyword_kind() {
            pg::KeywordKind::NoKeyword => Cow::Borrowed(raw),
            _ => keyword_case(raw, uppercase),
        };
        if previous.is_some_and(|previous| needs_space(previous, text.as_ref()))
            && !output.ends_with(char::is_whitespace)
        {
            output.push(' ');
        }
        output.push_str(text.as_ref());
        previous = Some(raw);
        cursor = end;
    }

    if preserve_comments {
        append_comments(&input[cursor..statement_end], output);
    }
    let trimmed_len = output[output_start..].trim_end().len();
    output.truncate(output_start + trimmed_len);
    if !output[output_start..].ends_with(';') {
        output.push(';');
    }
    Ok(())
}

fn append_comments(gap: &str, output: &mut String) {
    for comment in comments_in_gap(gap) {
        append_comment(&comment, output);
    }
}

fn append_comment(comment: &str, output: &mut String) {
    if !output.is_empty() && !output.ends_with(char::is_whitespace) {
        output.push(' ');
    }
    if let Some(body) = comment.strip_prefix("--") {
        output.push_str("/*");
        let body = body
            .replace("/*", "/ *")
            .replace("*/", "* /")
            .replace(['\r', '\n'], " ");
        let body = body.trim();
        if !body.is_empty() {
            output.push(' ');
            output.push_str(body);
            output.push(' ');
        }
        output.push_str("*/");
    } else {
        output.push_str(&comment.replace(['\r', '\n'], " "));
    }
    output.push(' ');
}

fn comments_in_gap(gap: &str) -> Vec<String> {
    let bytes = gap.as_bytes();
    let mut comments = Vec::new();
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index..].starts_with(b"--") {
            let start = index;
            index += 2;
            while index < bytes.len() && !matches!(bytes[index], b'\n' | b'\r') {
                index += 1;
            }
            comments.push(gap[start..index].to_owned());
        } else if bytes[index..].starts_with(b"/*") {
            let start = index;
            index += 2;
            let mut depth = 1usize;
            while index < bytes.len() && depth > 0 {
                if bytes[index..].starts_with(b"/*") {
                    depth += 1;
                    index += 2;
                } else if bytes[index..].starts_with(b"*/") {
                    depth -= 1;
                    index += 2;
                } else {
                    index += gap[index..].chars().next().unwrap().len_utf8();
                }
            }
            comments.push(gap[start..index].to_owned());
        } else {
            index += gap[index..].chars().next().unwrap().len_utf8();
        }
    }
    comments
}

fn format_query_lines<'a>(tokens: &[Token<'a>]) -> Vec<Doc<'a>> {
    if tokens.first().is_some_and(|token| is_word(token, "with")) {
        let (mut lines, rest) = format_with_clause(tokens);
        if !rest.is_empty() {
            lines.extend(format_query_lines(rest));
        }
        return lines;
    }

    let clauses = clause_starts(tokens);
    let select_end = clauses.first().map_or(tokens.len(), |(start, _)| *start);
    let (select_head_end, projections) = select_projections(tokens, select_end);
    let mut lines = if projections.len() == 1 {
        let (projection, _) = projections[0];
        let head = flat_sql_text(&tokens[..select_head_end]);
        vec![
            RcDoc::text(head)
                .append(
                    RcDoc::line()
                        .append(sql_doc_projection_body(projection))
                        .nest(2),
                )
                .group(),
        ]
    } else {
        let mut lines = vec![sql_doc(&tokens[..select_head_end])];
        for (projection, has_comma) in projections {
            let doc = RcDoc::text("  ").append(sql_doc_projection(projection));
            lines.push(if has_comma {
                doc.append(RcDoc::text(","))
            } else {
                doc
            });
        }
        lines
    };

    for (index, (start, keyword_len)) in clauses.iter().enumerate() {
        let end = clauses
            .get(index + 1)
            .map_or(tokens.len(), |(next_start, _)| *next_start);
        let clause = &tokens[*start..end];

        if is_set_operator(&clause[0]) {
            let set_end = if clause
                .get(1)
                .is_some_and(|token| is_word(token, "all") || is_word(token, "distinct"))
            {
                2
            } else {
                *keyword_len
            };
            lines.push(sql_doc(&clause[..set_end]));
            lines.extend(format_query_lines(&clause[set_end..]));
        } else {
            lines.extend(format_clause(clause, *keyword_len));
        }
    }

    lines
}

fn is_set_operator(token: &str) -> bool {
    match token.len() {
        5 => is_word(token, "union"),
        6 => is_word(token, "except"),
        9 => is_word(token, "intersect"),
        _ => false,
    }
}

fn select_projections<'s, 'a>(
    tokens: &'s [Token<'a>],
    select_end: usize,
) -> (usize, Vec<(&'s [Token<'a>], bool)>) {
    let mut head_end = 1;
    if tokens
        .get(head_end)
        .is_some_and(|token| is_word(token, "distinct") || is_word(token, "all"))
    {
        head_end += 1;
    }
    if tokens
        .get(head_end - 1)
        .is_some_and(|token| is_word(token, "distinct"))
        && tokens
            .get(head_end)
            .is_some_and(|token| is_word(token, "on"))
    {
        head_end += 1;
        if tokens.get(head_end).is_some_and(|token| token == "(")
            && let Some(close) = matching_paren(tokens, head_end)
        {
            head_end = close + 1;
        }
    }

    let items = split_top_level(&tokens[head_end..select_end], ",");
    let item_count = items.len();
    let projections = items
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| (!item.is_empty()).then_some((item, index + 1 < item_count)))
        .collect();
    (head_end, projections)
}

fn format_with_clause<'s, 'a>(tokens: &'s [Token<'a>]) -> (Vec<Doc<'a>>, &'s [Token<'a>]) {
    let mut docs: Vec<Doc<'a>> = Vec::new();
    let mut index = 1;
    if tokens
        .get(index)
        .is_some_and(|token| is_word(token, "recursive"))
    {
        index += 1;
    }
    let prefix_end = index;

    loop {
        let Some(as_index) = find_top_level(tokens, index, "as") else {
            return (vec![sql_doc(tokens)], &[]);
        };
        let mut open = as_index + 1;
        if tokens
            .get(open)
            .is_some_and(|token| is_word(token, "materialized"))
        {
            open += 1;
        } else if tokens.get(open).is_some_and(|token| is_word(token, "not"))
            && tokens
                .get(open + 1)
                .is_some_and(|token| is_word(token, "materialized"))
        {
            open += 2;
        }
        if !tokens.get(open).is_some_and(|token| token == "(") {
            return (vec![sql_doc(tokens)], &[]);
        }
        let Some(close) = matching_paren(tokens, open) else {
            return (vec![sql_doc(tokens)], &[]);
        };

        let cte = sql_doc(&tokens[index..open]);
        let cte = if docs.is_empty() {
            sql_doc_body(&tokens[..prefix_end])
                .append(RcDoc::text(" "))
                .append(cte)
        } else {
            cte
        };
        docs.push(
            cte.append(RcDoc::text(" "))
                .append(query_in_parens(&tokens[open..=close])),
        );
        index = close + 1;
        if tokens.get(index).is_some_and(|token| token == ",") {
            index += 1;
        } else {
            break;
        }
    }

    let last = docs.len() - 1;
    for doc in &mut docs[..last] {
        *doc = doc.clone().append(RcDoc::text(","));
    }
    (docs, &tokens[index..])
}

fn find_top_level(tokens: &[Token<'_>], from: usize, keyword: &str) -> Option<usize> {
    let mut index = from;
    while index < tokens.len() {
        if is_word(&tokens[index], keyword) {
            return Some(index);
        }
        index = matching_delimiter(tokens, index).map_or(index + 1, |close| close + 1);
    }
    None
}

fn query_in_parens<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    let inner = &tokens[1..tokens.len() - 1];
    RcDoc::text("(")
        .append(RcDoc::hardline().append(query_doc(inner)).nest(2))
        .append(RcDoc::hardline())
        .append(RcDoc::text(")"))
}

fn query_in_expression<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    let inner = &tokens[1..tokens.len() - 1];
    RcDoc::text("(")
        .append(RcDoc::hardline().append(query_doc(inner)))
        .append(RcDoc::hardline().append(RcDoc::text(")")).nest(-2))
}

fn subquery_doc<'a>(tokens: &[Token<'a>]) -> Option<Doc<'a>> {
    let start = usize::from(
        tokens
            .first()
            .is_some_and(|token| is_word(token, "from") || is_word(token, "using")),
    );
    if !tokens.get(start).is_some_and(|token| token == "(") {
        return None;
    }
    if !tokens
        .get(start + 1)
        .is_some_and(|token| is_word(token, "select") || is_word(token, "with"))
    {
        return None;
    }
    let close = matching_paren(tokens, start)?;
    let prefix = sql_doc(&tokens[..start])
        .append(RcDoc::text(" "))
        .append(query_in_parens(&tokens[start..=close]));
    if close + 1 < tokens.len() {
        Some(
            prefix
                .append(RcDoc::text(" "))
                .append(sql_doc(&tokens[close + 1..])),
        )
    } else {
        Some(prefix)
    }
}

fn query_doc<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    RcDoc::intersperse(format_query_lines(tokens), RcDoc::hardline())
}

fn format_from_clause<'a>(clause: &[Token<'a>]) -> Vec<Doc<'a>> {
    let joins = join_starts(clause);
    let mut starts = Vec::with_capacity(joins.len() + 1);
    starts.push(0);
    starts.extend(joins);

    starts
        .iter()
        .enumerate()
        .flat_map(|(index, start)| {
            let end = starts.get(index + 1).copied().unwrap_or(clause.len());
            let join = &clause[*start..end];
            let doc = if let Some(doc) = subquery_doc(join) {
                doc
            } else if index == 0 {
                sql_doc(join)
            } else {
                format_join_clause(join)
            };
            if index == 0 {
                vec![doc]
            } else {
                vec![RcDoc::text("  ").append(doc)]
            }
        })
        .collect()
}

fn format_join_clause<'a>(clause: &[Token<'a>]) -> Doc<'a> {
    let mut index = 1;
    while index < clause.len() {
        if is_word(&clause[index], "on") {
            return sql_doc_body(&clause[..index])
                .append(RcDoc::line())
                .append(sql_doc_body(&clause[index..]))
                .group()
                .nest(4);
        }
        index = matching_delimiter(clause, index).map_or(index + 1, |close| close + 1);
    }
    sql_doc(clause)
}

fn format_where_clause<'a>(clause: &[Token<'a>]) -> Vec<Doc<'a>> {
    let conditions = split_logical_conditions(&clause[1..]);
    let Some((_, first_condition)) = conditions.first() else {
        return vec![sql_doc(clause)];
    };

    let mut lines = vec![
        clause[0]
            .doc()
            .append(RcDoc::text(" "))
            .append(sql_doc(first_condition)),
    ];
    lines.extend(
        conditions
            .iter()
            .skip(1)
            .filter_map(|(connector, condition)| {
                let connector = connector.as_ref()?;
                Some(
                    RcDoc::text("  ")
                        .append(connector.doc())
                        .append(RcDoc::text(" "))
                        .append(sql_doc(condition)),
                )
            }),
    );
    lines
}

fn format_value_clause<'a>(clause: &[Token<'a>], keyword_len: usize) -> Doc<'a> {
    let values = split_top_level(&clause[keyword_len..], ",");
    let broken_values = RcDoc::intersperse(
        values.iter().map(|value| sql_doc(value)),
        RcDoc::text(",").append(RcDoc::hardline()),
    );
    let broken =
        sql_doc(&clause[..keyword_len]).append(RcDoc::hardline().append(broken_values).nest(2));
    let flat = sql_doc(&clause[..keyword_len])
        .append(RcDoc::text(" "))
        .append(sql_doc(&clause[keyword_len..]));
    RcDoc::flat_alt(broken, flat).group()
}

fn split_logical_conditions<'s, 'a>(
    tokens: &'s [Token<'a>],
) -> Vec<(Option<&'s Token<'a>>, &'s [Token<'a>])> {
    let mut conditions = Vec::new();
    let mut start = 0;
    let mut connector = None;

    let mut index = 0;
    while index < tokens.len() {
        if is_word(&tokens[index], "and") || is_word(&tokens[index], "or") {
            conditions.push((connector, &tokens[start..index]));
            connector = Some(&tokens[index]);
            start = index + 1;
        }
        index = matching_delimiter(tokens, index).map_or(index + 1, |close| close + 1);
    }
    conditions.push((connector, &tokens[start..]));
    conditions
}

fn clause_starts(tokens: &[Token<'_>]) -> Vec<(usize, usize)> {
    let mut clauses = Vec::new();
    let mut index = 1;

    while index < tokens.len() {
        let keyword_len = clause_length(tokens, index);
        if keyword_len > 0 {
            clauses.push((index, keyword_len));
            index += keyword_len;
            continue;
        }

        index = matching_delimiter(tokens, index).map_or(index + 1, |close| close + 1);
    }
    clauses
}

fn clause_length(tokens: &[Token<'_>], index: usize) -> usize {
    let token = &tokens[index];
    if is_word(token, "group") || is_word(token, "order") {
        return usize::from(
            tokens
                .get(index + 1)
                .is_some_and(|next| is_word(next, "by")),
        ) * 2;
    }
    usize::from(match token.len() {
        3 => is_word(token, "for"),
        4 => is_word(token, "from"),
        5 => {
            is_word(token, "where")
                || is_word(token, "limit")
                || is_word(token, "fetch")
                || is_word(token, "union")
        }
        6 => is_word(token, "having") || is_word(token, "offset") || is_word(token, "except"),
        9 => is_word(token, "returning") || is_word(token, "intersect"),
        _ => false,
    })
}

fn join_starts(clause: &[Token<'_>]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut index = 1;

    while index < clause.len() {
        if is_join_start(clause, index) {
            starts.push(index);
        }
        index = matching_delimiter(clause, index).map_or(index + 1, |close| close + 1);
    }
    starts
}

fn is_join_start(tokens: &[Token<'_>], index: usize) -> bool {
    let token = &tokens[index];
    if is_word(token, "join") {
        return !index
            .checked_sub(1)
            .and_then(|previous| tokens.get(previous))
            .is_some_and(|previous| is_join_modifier(previous) || is_word(previous, "outer"));
    }
    if !is_join_modifier(token) {
        return false;
    }
    if index > 0 && is_word(&tokens[index - 1], "natural") {
        return false;
    }

    let mut next = index + 1;
    if is_word(token, "natural") && tokens.get(next).is_some_and(|next| is_join_kind(next)) {
        next += 1;
    }
    if tokens.get(next).is_some_and(|next| is_word(next, "outer")) {
        tokens
            .get(next + 1)
            .is_some_and(|next| is_word(next, "join"))
    } else {
        tokens.get(next).is_some_and(|next| is_word(next, "join"))
    }
}

fn is_join_modifier(token: &str) -> bool {
    match token.len() {
        4 => is_word(token, "full") || is_word(token, "left"),
        5 => is_word(token, "right") || is_word(token, "inner") || is_word(token, "cross"),
        7 => is_word(token, "natural"),
        _ => false,
    }
}

fn is_join_kind(token: &str) -> bool {
    match token.len() {
        4 => is_word(token, "full") || is_word(token, "left"),
        5 => is_word(token, "right") || is_word(token, "inner"),
        _ => false,
    }
}

fn split_top_level<'s, 'a>(tokens: &'s [Token<'a>], separator: &str) -> Vec<&'s [Token<'a>]> {
    let mut items = Vec::new();
    let mut start = 0;

    let mut index = 0;
    while index < tokens.len() {
        if tokens[index] == separator {
            items.push(&tokens[start..index]);
            start = index + 1;
        }
        index = matching_delimiter(tokens, index).map_or(index + 1, |close| close + 1);
    }
    items.push(&tokens[start..]);
    items
}

fn sql_doc<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    sql_doc_body(tokens).nest(2)
}

fn sql_doc_body<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    sql_doc_body_with_layout(tokens, false, true)
}

fn sql_doc_argument<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    sql_doc_body_with_layout(tokens, false, false)
}

fn sql_doc_projection<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    sql_doc_projection_body(tokens).nest(2)
}

fn sql_doc_projection_body<'a>(tokens: &[Token<'a>]) -> Doc<'a> {
    sql_doc_body_with_layout(tokens, true, true)
}

fn sql_doc_body_with_layout<'a>(
    tokens: &[Token<'a>],
    indent_subqueries: bool,
    indent_operator_breaks: bool,
) -> Doc<'a> {
    let mut doc = RcDoc::nil();
    let mut previous: Option<&str> = None;
    let mut index = 0usize;

    while index < tokens.len() {
        let token = &tokens[index];
        let relation_columns = token.relation_column_list;
        if token == "("
            && tokens
                .get(index + 1)
                .is_some_and(|token| is_word(token, "select") || is_word(token, "with"))
            && let Some(close) = matching_paren(tokens, index)
        {
            let subquery = if indent_subqueries {
                query_in_parens(&tokens[index..=close])
            } else {
                query_in_expression(&tokens[index..=close])
            };
            if let Some(previous_token) = previous
                && (needs_space(previous_token, token) || is_word(previous_token, "lateral"))
            {
                doc = doc.append(if is_operator(previous_token) {
                    RcDoc::line().append(subquery).nest(2)
                } else {
                    RcDoc::text(" ").append(subquery)
                });
            } else {
                doc = doc.append(subquery);
            }
            previous = Some(")");
            index = close + 1;
            continue;
        }

        if token == "("
            && (is_function_call(tokens, index) || relation_columns)
            && let Some(close) = matching_paren(tokens, index)
        {
            if let Some(previous_token) = previous
                && (needs_space(previous_token, token) || relation_columns)
            {
                doc = doc.append(if is_operator(previous_token) {
                    RcDoc::line()
                        .append(parenthesized_list_doc(tokens, index, close))
                        .nest(2)
                } else {
                    RcDoc::text(" ").append(parenthesized_list_doc(tokens, index, close))
                });
            } else {
                doc = doc.append(parenthesized_list_doc(tokens, index, close));
            }
            previous = Some(")");
            index = close + 1;
            continue;
        }

        if token == "("
            && let Some(close) = matching_paren(tokens, index)
            && let Some(or_doc) = parenthesized_or_doc(&tokens[index..=close])
        {
            if let Some(previous_token) = previous
                && needs_space(previous_token, token)
            {
                doc = doc.append(if is_operator(previous_token) {
                    RcDoc::line().append(or_doc).nest(2)
                } else {
                    RcDoc::text(" ").append(or_doc)
                });
            } else {
                doc = doc.append(or_doc);
            }
            previous = Some(")");
            index = close + 1;
            continue;
        }

        if is_word(token, "case")
            && let Some(close) = matching_end(tokens, index)
            && let Some(case) = case_doc(tokens, index, close)
        {
            if let Some(previous_token) = previous
                && needs_space(previous_token, token)
            {
                doc = doc.append(RcDoc::text(" ").append(case));
            } else {
                doc = doc.append(case);
            }
            previous = Some("end");
            index = close + 1;
            continue;
        }

        if let Some(previous_token) = previous
            && is_operator(previous_token)
            && needs_space(previous_token, token)
        {
            let line = RcDoc::line().append(token.doc());
            doc = doc.append(if indent_operator_breaks {
                line.nest(2)
            } else {
                line
            });
            previous = Some(token);
            index += 1;
            continue;
        }

        if let Some(previous_token) = previous
            && needs_space(previous_token, token)
        {
            doc = doc.append(RcDoc::text(" "));
        }
        doc = doc.append(token.doc());
        previous = Some(token);
        index += 1;
    }
    doc.group()
}

fn parenthesized_or_doc<'a>(tokens: &[Token<'a>]) -> Option<Doc<'a>> {
    let inner = tokens.get(1..tokens.len().checked_sub(1)?)?;
    let conditions = split_logical_conditions(inner);
    if !conditions
        .iter()
        .any(|(connector, _)| connector.is_some_and(|token| is_word(token, "or")))
    {
        return None;
    }

    let mut contents = sql_doc_body(conditions[0].1);
    for (connector, condition) in conditions.iter().skip(1) {
        let Some(connector) = connector else {
            continue;
        };
        contents = contents
            .append(RcDoc::line())
            .append(connector.doc())
            .append(RcDoc::text(" "))
            .append(sql_doc_body(condition));
    }

    Some(
        RcDoc::text("(")
            .append(RcDoc::line_().append(contents).nest(2))
            .append(RcDoc::line_())
            .append(RcDoc::text(")"))
            .group(),
    )
}

fn matching_end(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    tokens
        .get(open)
        .filter(|token| is_word(token, "case"))?
        .matching_case_end
        .map(|offset| open + offset.get())
}

fn case_doc<'a>(tokens: &[Token<'a>], open: usize, close: usize) -> Option<Doc<'a>> {
    let uppercase = tokens[open] == "CASE";
    let case = split_case_arms(&tokens[open + 1..close]);
    if case.arms.len() < 2 {
        return None;
    }

    let case_keyword = if uppercase { "CASE" } else { "case" };
    let end_keyword = if uppercase { "END" } else { "end" };
    let mut header = RcDoc::text(case_keyword);
    if let Some(selector) = case.selector {
        header = header
            .append(RcDoc::text(" "))
            .append(sql_doc_body(selector));
    }

    let arms_doc = RcDoc::intersperse(
        case.arms.iter().map(|(kind, arm)| {
            RcDoc::text(case_arm_keyword(*kind, uppercase))
                .append(RcDoc::text(" "))
                .append(sql_doc_body(arm))
        }),
        RcDoc::line(),
    );
    Some(
        header
            .append(RcDoc::line().append(arms_doc).nest(2))
            .append(RcDoc::line())
            .append(RcDoc::text(end_keyword))
            .group(),
    )
}

#[derive(Clone, Copy)]
enum CaseArm {
    When,
    Else,
}

struct CaseParts<'s, 'a> {
    selector: Option<&'s [Token<'a>]>,
    arms: Vec<(CaseArm, &'s [Token<'a>])>,
}

fn case_arm_keyword(arm: CaseArm, uppercase: bool) -> &'static str {
    match arm {
        CaseArm::When if uppercase => "WHEN",
        CaseArm::When => "when",
        CaseArm::Else if uppercase => "ELSE",
        CaseArm::Else => "else",
    }
}

fn split_case_arms<'s, 'a>(tokens: &'s [Token<'a>]) -> CaseParts<'s, 'a> {
    let mut arms = Vec::new();
    let mut start = 0;
    let mut selector = None;
    let mut kind: Option<CaseArm> = None;

    let mut index = 0;
    while index < tokens.len() {
        if is_word(&tokens[index], "case")
            && let Some(close) = matching_end(tokens, index)
        {
            index = close + 1;
            continue;
        }
        if let Some(close) = matching_delimiter(tokens, index) {
            index = close + 1;
            continue;
        }
        if is_word(&tokens[index], "when") || is_word(&tokens[index], "else") {
            if let Some(previous) = kind.take() {
                arms.push((previous, &tokens[start..index]));
            } else if is_word(&tokens[index], "when") && index > 0 {
                selector = Some(&tokens[..index]);
            }
            kind = Some(if is_word(&tokens[index], "when") {
                CaseArm::When
            } else {
                CaseArm::Else
            });
            start = index + 1;
        }
        index += 1;
    }
    if let Some(previous) = kind {
        arms.push((previous, &tokens[start..]));
    }
    CaseParts { selector, arms }
}

fn parenthesized_list_doc<'a>(tokens: &[Token<'a>], open: usize, close: usize) -> Doc<'a> {
    let arguments = split_top_level(&tokens[open + 1..close], ",")
        .into_iter()
        .filter(|argument| !argument.is_empty())
        .collect::<Vec<_>>();
    let args = RcDoc::intersperse(
        arguments.iter().map(|argument| sql_doc_argument(argument)),
        RcDoc::text(",").append(RcDoc::line()),
    );
    RcDoc::text("(")
        .append(RcDoc::line_().append(args).nest(2))
        .append(RcDoc::line_())
        .append(RcDoc::text(")"))
        .group()
}

fn flat_sql_text(tokens: &[Token]) -> String {
    let mut output = String::new();
    let mut previous: Option<&str> = None;
    for token in tokens {
        if previous.is_some_and(|previous| needs_space(previous, token)) {
            output.push(' ');
        }
        output.push_str(token);
        previous = Some(token);
    }
    output
}

fn is_function_call(tokens: &[Token<'_>], open: usize) -> bool {
    let Some(name) = open.checked_sub(1).and_then(|index| tokens.get(index)) else {
        return false;
    };
    if is_keyword_before_paren(name) {
        return false;
    }

    is_identifier_token(name)
}

fn is_keyword_before_paren(token: &str) -> bool {
    match token.len() {
        2 => {
            is_word(token, "in")
                || is_word(token, "on")
                || is_word(token, "as")
                || is_word(token, "to")
        }
        3 => {
            is_word(token, "end")
                || is_word(token, "not")
                || is_word(token, "key")
                || is_word(token, "gin")
        }
        4 => {
            is_word(token, "from")
                || is_word(token, "over")
                || is_word(token, "case")
                || is_word(token, "when")
                || is_word(token, "then")
                || is_word(token, "else")
                || is_word(token, "list")
                || is_word(token, "hash")
                || is_word(token, "enum")
        }
        5 => {
            is_word(token, "using")
                || is_word(token, "check")
                || is_word(token, "range")
                || is_word(token, "table")
        }
        6 => {
            is_word(token, "values")
                || is_word(token, "exists")
                || is_word(token, "select")
                || is_word(token, "filter")
                || is_word(token, "unique")
        }
        7 => is_word(token, "include"),
        8 => is_word(token, "conflict") || is_word(token, "inherits"),
        _ => false,
    }
}

fn relation_name_end(tokens: &[Token<'_>], start: usize) -> Option<usize> {
    let mut index = start;
    if tokens
        .get(index)
        .is_some_and(|token| is_word(token, "only"))
    {
        index += 1;
    }
    if !tokens
        .get(index)
        .is_some_and(|token| is_identifier_token(token))
    {
        return None;
    }
    index += 1;
    while tokens.get(index).is_some_and(|token| token == ".") {
        index += 1;
        if !tokens
            .get(index)
            .is_some_and(|token| is_identifier_token(token))
        {
            return None;
        }
        index += 1;
    }
    Some(index)
}

fn is_identifier_token(token: &str) -> bool {
    token.starts_with('"')
        || token
            .chars()
            .next()
            .is_some_and(|first| first == '_' || first.is_alphabetic())
}

fn matching_delimiter(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    let token = tokens.get(open)?;
    if token != "(" && token != "[" {
        return None;
    }
    token.matching_delimiter.map(|offset| open + offset.get())
}

fn matching_paren(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    (tokens.get(open)? == "(")
        .then(|| matching_delimiter(tokens, open))
        .flatten()
}

fn needs_space(previous: &str, current: &str) -> bool {
    match current {
        "," | "." | "::" | ")" | "]" | ";" | "[" => false,
        "(" => is_operator(previous) || is_keyword_before_paren(previous),
        _ => !matches!(previous, "." | "::" | "(" | "["),
    }
}

fn is_operator(token: &str) -> bool {
    matches!(
        token,
        "=" | "<>"
            | "!="
            | "<"
            | ">"
            | "<="
            | ">="
            | "+"
            | "-"
            | "*"
            | "/"
            | "%"
            | "||"
            | "&&"
            | "&"
            | "|"
            | "^"
            | "~"
            | "!"
            | "@"
            | "->"
            | "->>"
            | "#>"
            | "#>>"
    )
}

fn is_word(token: &str, keyword: &str) -> bool {
    token.eq_ignore_ascii_case(keyword)
}

fn tokenize_statements<'a>(
    input: &'a str,
    scanned_tokens: &[pg::ScanToken],
    statement_ranges: &[TokenRange],
    uppercase: bool,
    preserve_comments: bool,
) -> Result<(Vec<Token<'a>>, Vec<TokenRange>), Box<dyn Error>> {
    let token_count = statement_ranges.iter().map(|range| range.len()).sum();
    let mut tokens = Vec::with_capacity(token_count);
    let mut ranges = Vec::with_capacity(statement_ranges.len());

    for range in statement_ranges {
        let range_start = tokens.len();
        for scanned in &scanned_tokens[range.clone()] {
            let start = usize::try_from(scanned.start)?;
            let end = usize::try_from(scanned.end)?;
            let text = &input[start..end];
            let is_comment = text.starts_with("--") || text.starts_with("/*");
            if is_comment && !preserve_comments {
                continue;
            }
            tokens.push(Token {
                text: if is_comment {
                    Cow::Owned(normalized_comment(text))
                } else {
                    match scanned.keyword_kind() {
                        pg::KeywordKind::NoKeyword => Cow::Borrowed(text),
                        _ => keyword_case(text, uppercase),
                    }
                },
                matching_delimiter: None,
                matching_case_end: None,
                relation_column_list: false,
            });
        }

        let token_range = range_start..tokens.len();
        if token_range.is_empty() {
            continue;
        }
        let statement_tokens = &mut tokens[token_range.clone()];
        annotate_tokens(statement_tokens);
        mark_relation_column_lists(statement_tokens);
        ranges.push(token_range);
    }

    Ok((tokens, ranges))
}

fn statement_token_ranges(
    input: &str,
    statements: &[&str],
    scanned_tokens: &[pg::ScanToken],
) -> Result<Vec<TokenRange>, Box<dyn Error>> {
    let mut ranges = Vec::new();
    let input_start = input.as_ptr() as usize;
    let mut scan_index = 0usize;

    for statement in statements {
        let statement_start = (statement.as_ptr() as usize)
            .checked_sub(input_start)
            .ok_or("statement is not a slice of the input")?;
        let statement_end = statement_start
            .checked_add(statement.len())
            .ok_or("statement range overflows")?;
        if statement_end > input.len() {
            return Err("statement range exceeds input".into());
        }

        while scan_index < scanned_tokens.len()
            && usize::try_from(scanned_tokens[scan_index].start)? < statement_start
        {
            scan_index += 1;
        }
        let range_start = scan_index;
        while scan_index < scanned_tokens.len()
            && usize::try_from(scanned_tokens[scan_index].start)? < statement_end
        {
            scan_index += 1;
        }
        ranges.push(range_start..scan_index);
    }
    Ok(ranges)
}

fn keyword_case<'a>(text: &'a str, uppercase: bool) -> Cow<'a, str> {
    let needs_case_change = if uppercase {
        text.bytes().any(|byte| byte.is_ascii_lowercase())
    } else {
        text.bytes().any(|byte| byte.is_ascii_uppercase())
    };
    if !needs_case_change {
        Cow::Borrowed(text)
    } else if uppercase {
        Cow::Owned(text.to_ascii_uppercase())
    } else {
        Cow::Owned(text.to_ascii_lowercase())
    }
}

fn annotate_tokens(tokens: &mut [Token<'_>]) {
    let mut delimiter_stack = Vec::new();
    let mut case_stack = Vec::new();
    for index in 0..tokens.len() {
        match tokens[index].text.as_ref() {
            "(" => delimiter_stack.push((index, false)),
            "[" => delimiter_stack.push((index, true)),
            ")" | "]" => {
                if let Some((open, bracket)) = delimiter_stack.last().copied()
                    && bracket == (tokens[index] == "]")
                {
                    delimiter_stack.pop();
                    tokens[open].matching_delimiter = NonZeroUsize::new(index - open);
                }
            }
            _ => {}
        }
        if is_word(&tokens[index], "case") {
            case_stack.push(index);
        } else if is_word(&tokens[index], "end")
            && let Some(open) = case_stack.pop()
        {
            tokens[open].matching_case_end = NonZeroUsize::new(index - open);
        }
    }
}

fn mark_relation_column_lists(tokens: &mut [Token<'_>]) {
    let mut opens = Vec::new();
    if tokens.first().is_some_and(|token| is_word(token, "create")) {
        if let Some(table_index) = find_top_level(tokens, 1, "table") {
            let mut relation_start = table_index + 1;
            if tokens
                .get(relation_start)
                .is_some_and(|token| is_word(token, "if"))
                && tokens
                    .get(relation_start + 1)
                    .is_some_and(|token| is_word(token, "not"))
                && tokens
                    .get(relation_start + 2)
                    .is_some_and(|token| is_word(token, "exists"))
            {
                relation_start += 3;
            }
            if let Some(open) = relation_name_end(tokens, relation_start)
                && tokens.get(open).is_some_and(|token| token == "(")
            {
                opens.push(open);
            }
        }
        if let Some(index_index) = find_top_level(tokens, 1, "index")
            && let Some(on_index) = find_top_level(tokens, index_index + 1, "on")
            && let Some(open) = relation_name_end(tokens, on_index + 1)
            && tokens.get(open).is_some_and(|token| token == "(")
        {
            opens.push(open);
        }
    } else if tokens.first().is_some_and(|token| is_word(token, "insert"))
        && let Some(into_index) = find_top_level(tokens, 1, "into")
        && let Some(mut open) = relation_name_end(tokens, into_index + 1)
    {
        if tokens.get(open).is_some_and(|token| is_word(token, "as")) {
            open += 2;
        }
        if tokens.get(open).is_some_and(|token| token == "(") {
            opens.push(open);
        }
    }
    for open in opens {
        tokens[open].relation_column_list = true;
    }
}

fn normalized_comment(comment: &str) -> String {
    let mut output = String::new();
    append_comment(comment, &mut output);
    output.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format_sql(input: &str, width: usize, uppercase: bool) -> Result<String, Box<dyn Error>> {
        SqlFormatter::with_options(FormatOptions::default().width(width).uppercase(uppercase))
            .format(input)
    }

    fn format_sql_compact(input: &str, uppercase: bool) -> Result<String, Box<dyn Error>> {
        SqlFormatter::with_options(FormatOptions::default().uppercase(uppercase).compact())
            .format(input)
    }

    #[test]
    fn formatter_defaults_to_stripping_comments() {
        assert_eq!(
            SqlFormatter::new().format("select 1 -- note").unwrap(),
            "select 1;\n"
        );
    }

    #[test]
    fn formatter_uses_chained_options_for_both_modes() {
        let options = FormatOptions::default()
            .uppercase(true)
            .preserve_comments(true)
            .pretty();
        let formatter = SqlFormatter::with_options(options);

        assert_eq!(
            formatter.format("select 1 -- note").unwrap(),
            "SELECT 1 /* note */;\n"
        );
        let compact_formatter = SqlFormatter::with_options(options.compact());
        assert_eq!(
            compact_formatter.format("select 1 -- note").unwrap(),
            "SELECT 1 /* note */;\n"
        );
    }

    #[test]
    fn formatter_uses_configured_width() {
        let formatter = SqlFormatter::with_options(FormatOptions::default().width(24));

        assert_eq!(
            formatter
                .format("select a_long_name + another_long_name from t")
                .unwrap(),
            "select\n  a_long_name +\n    another_long_name\nfrom t;\n"
        );
    }

    #[test]
    fn format_layout_parses_and_displays_names() {
        assert_eq!(
            "pretty".parse::<FormatLayout>().unwrap(),
            FormatLayout::Pretty
        );
        assert_eq!(
            "compact".parse::<FormatLayout>().unwrap(),
            FormatLayout::Compact
        );
        assert_eq!(FormatLayout::Pretty.to_string(), "pretty");
        assert_eq!(FormatLayout::Compact.to_string(), "compact");
        assert_eq!(
            "other".parse::<FormatLayout>().unwrap_err().to_string(),
            "invalid format layout \"other\": expected pretty or compact"
        );
    }

    #[test]
    fn formats_select_clauses_and_joins() {
        let sql = "select\n  u.id,\n  u.first_name,\n  count(o.id) as total_orders\nfrom users u\nleft join orders o on u.id = o.user_id\nwhere u.status = 'active'\n  and o.created_at >= '2025-01-01'\ngroup by 1, 2\norder by total_orders desc;";
        assert_eq!(
            format_sql(sql, 80, false).unwrap(),
            "select\n  u.id,\n  u.first_name,\n  count(o.id) as total_orders\nfrom users u\n  left join orders o on u.id = o.user_id\nwhere u.status = 'active'\n  and o.created_at >= '2025-01-01'\ngroup by 1, 2\norder by total_orders desc;\n"
        );
    }

    #[test]
    fn formats_nested_case_expressions_without_splitting_inner_arms() {
        assert_eq!(
            format_sql(
                "select case when x then case when y then 1 else 2 end else 3 end",
                80,
                false
            )
            .unwrap(),
            "select case when x then case when y then 1 else 2 end else 3 end;\n"
        );
    }

    #[test]
    fn keeps_single_select_projection_on_the_select_line() {
        assert_eq!(
            format_sql(
                "select display_name from sales.customer where display_name ~ '^[A-Z]'",
                80,
                false
            )
            .unwrap(),
            "select display_name\nfrom sales.customer\nwhere display_name ~ '^[A-Z]';\n"
        );
        assert_eq!(
            format_sql("select * from sales.customer", 80, false).unwrap(),
            "select *\nfrom sales.customer;\n"
        );
        assert_eq!(format_sql("select 1", 80, false).unwrap(), "select 1;\n");
    }

    #[test]
    fn formats_deeply_nested_function_calls() {
        let depth = 64;
        let sql = format!("select {}1{};", "f(".repeat(depth), ")".repeat(depth));
        let expected = format!("select {}1{};\n", "f(".repeat(depth), ")".repeat(depth));
        assert_eq!(format_sql(&sql, 512, false).unwrap(), expected);
    }

    #[test]
    fn formats_array_subscripts_and_keeps_array_commas_in_the_projection() {
        assert_eq!(
            format_sql("select array_col[1], array_length(array_col, 1), array_append(array_col, 9), array_prepend(0, array_col), array_cat(array_col, ARRAY[7, 8]), array_col && ARRAY[1, 2] as overlaps, array_col @> ARRAY[1] as contains, unnest(array_col) as elem from demo.types_example", 80, true)
            .unwrap(),
            "SELECT\n  array_col[1],\n  array_length(array_col, 1),\n  array_append(array_col, 9),\n  array_prepend(0, array_col),\n  array_cat(array_col, ARRAY[7, 8]),\n  array_col && ARRAY[1, 2] AS OVERLAPS,\n  array_col @> ARRAY[1] AS contains,\n  unnest(array_col) AS elem\nFROM demo.types_example;\n"
        );
    }

    #[test]
    fn formats_multiple_statements() {
        assert_eq!(
            format_sql("select 1; select 2;", 80, false).unwrap(),
            "select 1;\n\nselect 2;\n"
        );
    }

    #[test]
    fn preserves_embedded_semicolons_while_stripping_comments() {
        assert_eq!(
            format_sql(
                "select ';' /* ; retained */; -- ; discarded\nselect 2",
                80,
                false
            )
            .unwrap(),
            "select ';';\n\nselect 2;\n"
        );
    }

    #[test]
    fn keeps_begin_atomic_body_semicolons_inside_the_function() {
        let sql = "CREATE FUNCTION f(x integer) RETURNS integer LANGUAGE SQL BEGIN ATOMIC SELECT CASE WHEN x > 0 THEN x ELSE 0 END; SELECT x + 1; END;";
        let statements = pg_query::split_with_parser(sql).unwrap();
        let scanned_tokens = pg_query::scan_tokens(sql).unwrap();
        let ranges = statement_token_ranges(sql, &statements, &scanned_tokens).unwrap();
        let statements = ranges
            .iter()
            .map(|range| {
                let start = scanned_tokens[range.start].start as usize;
                let end = scanned_tokens[range.end - 1].end as usize;
                &sql[start..end]
            })
            .collect::<Vec<_>>();

        assert_eq!(statements, pg_query::split_with_parser(sql).unwrap());
        assert_eq!(statements.len(), 1);
        let formatted = format_sql(sql, 80, false).unwrap();
        assert_eq!(formatted.matches(';').count(), 3);
        assert!(!formatted.contains("\n\n"));
    }

    #[test]
    fn rejects_syntactically_invalid_sql() {
        assert!(format_sql("select from", 80, false).is_err());
    }

    #[test]
    fn ignores_empty_and_comment_only_statements() {
        assert_eq!(
            format_sql("; -- comment only\n; /* another comment */", 80, false).unwrap(),
            ""
        );
    }

    #[test]
    fn formats_delete_where_clause_like_select() {
        assert_eq!(
            format_sql("delete from sales.session where ended_at is not null and ended_at < now() - '90 days'::interval returning session_id", 80, false)
            .unwrap(),
            "delete from sales.session\nwhere ended_at is not null\n  and ended_at < now() - '90 days'::interval\nreturning session_id;\n"
        );
    }

    #[test]
    fn formats_delete_using_sources_like_from_clauses() {
        assert_eq!(
            format_sql("delete from sales.session s using sales.order o join sales.customer c on o.customer_id = c.customer_id where s.customer_id = c.customer_id returning s.session_id", 80, false)
            .unwrap(),
            "delete from sales.session s\nusing sales.order o\n  join sales.customer c on o.customer_id = c.customer_id\nwhere s.customer_id = c.customer_id\nreturning s.session_id;\n"
        );
        assert_eq!(
            format_sql("delete from sales.session s using (select customer_id from sales.customer) c where s.customer_id = c.customer_id returning s.session_id", 80, false)
            .unwrap(),
            "delete from sales.session s\nusing (\n  select customer_id\n  from sales.customer\n) c\nwhere s.customer_id = c.customer_id\nreturning s.session_id;\n"
        );
    }

    #[test]
    fn formats_update_where_clause_like_select() {
        assert_eq!(
            format_sql("update sales.session set ended_at = now() where ended_at is not null and ended_at < now() - '90 days'::interval returning session_id", 80, false)
            .unwrap(),
            "update sales.session\nset ended_at = now()\nwhere ended_at is not null\n  and ended_at < now() - '90 days'::interval\nreturning session_id;\n"
        );
    }

    #[test]
    fn separates_not_from_parenthesized_conditions() {
        assert_eq!(
            format_sql(
                "select 1 where not(cat.category_name = 'home goods')",
                80,
                false
            )
            .unwrap(),
            "select 1\nwhere not (cat.category_name = 'home goods');\n"
        );
    }

    #[test]
    fn wraps_group_and_order_values_when_they_do_not_fit() {
        assert_eq!(
            format_sql("select x from t group by first_category, second_category order by first_category desc, second_category asc", 32, false)
            .unwrap(),
            "select x\nfrom t\ngroup by\n  first_category,\n  second_category\norder by\n  first_category desc,\n  second_category asc;\n"
        );
    }

    #[test]
    fn wraps_expressions_at_operators() {
        assert_eq!(
            format_sql("select a_long_name + another_long_name from t", 24, false).unwrap(),
            "select\n  a_long_name +\n    another_long_name\nfrom t;\n"
        );
    }

    #[test]
    fn indents_wrapped_expression_operands() {
        assert_eq!(
            format_sql(
                "select c.first_name || ' ' || c.last_name as customer_name from customers c",
                32,
                false
            )
            .unwrap(),
            "select\n  c.first_name ||\n    ' ' ||\n    c.last_name as customer_name\nfrom customers c;\n"
        );
    }

    #[test]
    fn wraps_parenthesized_or_conditions() {
        assert_eq!(
            format_sql("select 1 where c.account_status = 'active' and o.created_at >= '2025-01-01' and (cat.category_name = 'home goods' or cat.category_name = 'electronics')", 60, false)
            .unwrap(),
            "select 1\nwhere c.account_status = 'active'\n  and o.created_at >= '2025-01-01'\n  and (\n    cat.category_name = 'home goods'\n    or cat.category_name = 'electronics'\n  );\n"
        );
        assert_eq!(
            format_sql("select 1 where c.account_status = 'active' and o.created_at >= '2025-01-01' and (cat.category_name = 'home goods' or cat.category_name = 'electronics')", 120, false)
            .unwrap(),
            "select 1\nwhere c.account_status = 'active'\n  and o.created_at >= '2025-01-01'\n  and (cat.category_name = 'home goods' or cat.category_name = 'electronics');\n"
        );
    }

    #[test]
    fn indents_wrapped_function_arguments_under_the_call() {
        assert_eq!(
            format_sql(
                "select sum(first_component + second_component + third_component) from t",
                32,
                false
            )
            .unwrap(),
            "select\n  sum(\n    first_component +\n    second_component +\n    third_component\n  )\nfrom t;\n"
        );
    }

    #[test]
    fn preserves_comments_without_deparsing() {
        let formatter =
            SqlFormatter::with_options(FormatOptions::default().width(80).preserve_comments(true));
        let formatted = formatter.format("select 1 -- keep me\n").unwrap();
        assert_eq!(formatted, "select 1 /* keep me */;\n");
    }

    #[test]
    fn strips_comments_by_default_without_changing_string_literals() {
        assert_eq!(
            format_sql(
                "select '-- keep me' /* remove me */ -- remove me too\n",
                80,
                false
            )
            .unwrap(),
            "select '-- keep me';\n"
        );
    }

    #[test]
    fn preserves_block_and_line_comments_when_requested() {
        assert_eq!(
            SqlFormatter::with_options(FormatOptions::default().width(80).preserve_comments(true))
                .format("select 1 /* keep */ -- also keep\n")
                .unwrap(),
            "select 1 /* keep */ /* also keep */;\n"
        );
    }

    #[test]
    fn keeps_natural_join_modifiers_together() {
        assert_eq!(
            format_sql("select * from a natural left join b", 80, false).unwrap(),
            "select *\nfrom a\n  natural left join b;\n"
        );
    }

    #[test]
    fn keeps_outer_join_kind_together() {
        assert_eq!(
            format_sql(
                "select 1 from a left outer join b on a.id = b.id",
                80,
                false
            )
            .unwrap(),
            "select 1\nfrom a\n  left outer join b on a.id = b.id;\n"
        );
    }

    #[test]
    fn indents_each_join_under_from() {
        assert_eq!(
            format_sql(
                "select * from a join b on a.id = b.id left join c on b.id = c.id cross join d",
                80,
                false
            )
            .unwrap(),
            "select *\nfrom a\n  join b on a.id = b.id\n  left join c on b.id = c.id\n  cross join d;\n"
        );
    }

    #[test]
    fn moves_a_long_on_clause_under_the_join() {
        assert_eq!(
            format_sql(
                "select * from users u left join orders o on u.id = o.user_id",
                30,
                false
            )
            .unwrap(),
            "select *\nfrom users u\n  left join orders o\n    on u.id = o.user_id;\n"
        );
    }

    #[test]
    fn spaces_distinct_on_parentheses() {
        assert_eq!(
            format_sql("select distinct on (id) id from t", 80, false).unwrap(),
            "select distinct on (id) id\nfrom t;\n"
        );
    }

    #[test]
    fn compact_places_each_statement_on_its_own_line() {
        assert_eq!(
            format_sql_compact(
                "select  1    ;   delete from users where 1=0 and 0<>0",
                true
            )
            .unwrap(),
            "SELECT 1;\nDELETE FROM users WHERE 1 = 0 AND 0 <> 0;\n"
        );
    }

    #[test]
    fn compact_formats_comments_across_statements() {
        assert_eq!(
            format_sql_compact("select 1 /* first */; select 2 /* second */;", false).unwrap(),
            "select 1;\nselect 2;\n"
        );
    }

    #[test]
    fn compact_preserves_comments_when_requested() {
        assert_eq!(
            SqlFormatter::with_options(FormatOptions::default().compact().preserve_comments(true))
                .format("select 1 /* first */; select 2 -- second\n")
                .unwrap(),
            "select 1 /* first */;\nselect 2 /* second */;\n"
        );
    }

    #[test]
    fn uppercases_keywords_without_changing_identifiers_or_literals() {
        assert_eq!(
            format_sql(
                "select u.id, count(o.id) as total_orders from users u where u.status = 'active'",
                80,
                true
            )
            .unwrap(),
            "SELECT\n  u.id,\n  count(o.id) AS total_orders\nFROM users u\nWHERE u.status = 'active';\n"
        );
    }

    #[test]
    fn compact_strips_comments_by_default() {
        assert_eq!(
            format_sql_compact("select 1 -- keep me\n", false).unwrap(),
            "select 1;\n"
        );
    }

    #[test]
    fn uppercases_keywords_in_generic_statements() {
        assert_eq!(
            format_sql(
                "create table if not exists sales.event_log(id integer)",
                80,
                true
            )
            .unwrap(),
            "CREATE TABLE IF NOT EXISTS sales.event_log (id INTEGER);\n"
        );
    }

    #[test]
    fn spaces_check_constraint_parenthesis() {
        assert_eq!(
            format_sql("create table t(price_cents integer not null check(price_cents >= 0), other_col integer)", 80, false)
            .unwrap(),
            "create table t (\n  price_cents integer not null check (price_cents >= 0),\n  other_col integer\n);\n"
        );
    }

    #[test]
    fn spaces_key_constraint_parentheses() {
        assert_eq!(
            format_sql("create table t(product_id integer, sku text, primary key(product_id), unique(sku))", 80, false)
            .unwrap(),
            "create table t (\n  product_id integer,\n  sku text,\n  primary key (product_id),\n  unique (sku)\n);\n"
        );
    }

    #[test]
    fn spaces_inherits_parenthesis() {
        assert_eq!(
            format_sql(
                "create table t(id integer) inherits(sales.order)",
                80,
                false
            )
            .unwrap(),
            "create table t (id integer) inherits (sales.order);\n"
        );
    }

    #[test]
    fn spaces_ddl_keywords_and_index_relation_parentheses() {
        assert_eq!(
            format_sql("create type sales.order_status as enum('pending', 'paid'); create table t (occurred date) partition by range(occurred); create table part partition of t for values from ('2024-01-01') to('2025-01-01'); create index idx_customer_name on sales.customer(upper(display_name)); create index idx_customer_metadata on sales.customer using gin(metadata) include(status, total_cents)", 80, false)
            .unwrap(),
            "create type sales.order_status as enum ('pending', 'paid');\n\ncreate table t (occurred date) partition by range (occurred);\n\ncreate table part partition of t\nfor values\nfrom ('2024-01-01') to ('2025-01-01');\n\ncreate index idx_customer_name on sales.customer (upper(display_name));\n\ncreate index idx_customer_metadata on sales.customer using gin (metadata) include (status, total_cents);\n"
        );
    }

    #[test]
    fn formats_insert_values_rows_and_target_columns() {
        assert_eq!(
            format_sql("insert into sales.customer(email, full_name, country_code, balance) values ('ada@example.com', 'Ada Lovelace', 'GB', 120.00); insert into sales.customer(email, display_name, country_code, balance, metadata) values ('grace@example.com', 'Grace Hopper', 'US', 75.50, '{\"tier\":\"gold\"}'),('alan@example.com', 'Alan Turing', 'GB', 200.00, '{\"tier\":\"platinum\"}'),('katherine@example.com', 'Katherine Johnson', 'US', 50.25, '{}')", 80, false)
            .unwrap(),
            "insert into sales.customer (email, full_name, country_code, balance)\nvalues ('ada@example.com', 'Ada Lovelace', 'GB', 120.00);\n\ninsert into sales.customer (\n  email,\n  display_name,\n  country_code,\n  balance,\n  metadata\n)\nvalues\n  ('grace@example.com', 'Grace Hopper', 'US', 75.50, '{\"tier\":\"gold\"}'),\n  ('alan@example.com', 'Alan Turing', 'GB', 200.00, '{\"tier\":\"platinum\"}'),\n  ('katherine@example.com', 'Katherine Johnson', 'US', 50.25, '{}');\n"
        );
    }

    #[test]
    fn formats_insert_on_conflict_after_nested_values() {
        assert_eq!(
            format_sql("insert into t (id, value) values (1, lower('on')), (2, 'x') on conflict (id) do update set value = excluded.value returning id", 80, false)
            .unwrap(),
            "insert into t (id, value)\nvalues\n  (1, lower('on')),\n  (2, 'x')\non conflict (id) do update set value = excluded.value\nreturning id;\n"
        );
    }

    #[test]
    fn formats_insert_select_with_query_rules() {
        assert_eq!(
            format_sql("insert into sales.customer(email, display_name, country_code) select 'copy-' || email, display_name, country_code from sales.customer where country_code = 'US'", 80, false)
            .unwrap(),
            "insert into sales.customer (email, display_name, country_code)\nselect\n  'copy-' || email,\n  display_name,\n  country_code\nfrom sales.customer\nwhere country_code = 'US';\n"
        );
    }

    #[test]
    fn formats_create_function_clauses_on_separate_lines() {
        let sql = "CREATE OR REPLACE FUNCTION sales.orders_for_customer(p_customer_id BIGINT) RETURNS TABLE(\n  order_id BIGINT,\n  status TEXT,\n  total_cents INTEGER\n) LANGUAGE SQL STABLE AS $$\n    SELECT order_id, status, total_cents\n    FROM sales.order\n    WHERE customer_id = p_customer_id\n    ORDER BY placed_at DESC;\n$$;";
        assert_eq!(
            format_sql(sql, 80, true).unwrap(),
            "CREATE OR REPLACE FUNCTION sales.orders_for_customer(p_customer_id BIGINT)\nRETURNS TABLE (\n  order_id BIGINT,\n  status TEXT,\n  total_cents INTEGER\n)\nLANGUAGE SQL STABLE\nAS $$\n    SELECT order_id, status, total_cents\n    FROM sales.order\n    WHERE customer_id = p_customer_id\n    ORDER BY placed_at DESC;\n$$;\n"
        );
    }

    #[test]
    fn formats_sql_standard_function_body_on_separate_lines() {
        assert_eq!(
            format_sql("CREATE FUNCTION add(a integer, b integer) RETURNS integer LANGUAGE SQL BEGIN ATOMIC SELECT a + b; END;", 80, false)
            .unwrap(),
            "create function add(a integer, b integer)\nreturns integer\nlanguage sql\nbegin atomic\n  select a + b;\nend;\n"
        );
    }

    #[test]
    fn formats_create_procedure_clauses_on_separate_lines() {
        let sql = "CREATE OR REPLACE PROCEDURE sales.transfer_funds(\n  p_from BIGINT,\n  p_to BIGINT,\n  p_amount NUMERIC\n) LANGUAGE plpgsql AS $$\nBEGIN\n    UPDATE sales.customer SET balance = balance - p_amount WHERE customer_id = p_from;\n    UPDATE sales.customer SET balance = balance + p_amount WHERE customer_id = p_to;\n    COMMIT;\nEND;\n$$;";
        assert_eq!(
            format_sql(sql, 80, true).unwrap(),
            "CREATE OR REPLACE PROCEDURE sales.transfer_funds(\n  p_from BIGINT,\n  p_to BIGINT,\n  p_amount NUMERIC\n)\nLANGUAGE plpgsql\nAS $$\nBEGIN\n    UPDATE sales.customer SET balance = balance - p_amount WHERE customer_id = p_from;\n    UPDATE sales.customer SET balance = balance + p_amount WHERE customer_id = p_to;\n    COMMIT;\nEND;\n$$;\n"
        );
    }

    #[test]
    fn formats_set_operators_on_their_own_line() {
        assert_eq!(
            format_sql("select email from sales.customer where country_code = 'US' union all select email from sales.customer where balance > 100", 80, false)
            .unwrap(),
            "select email\nfrom sales.customer\nwhere country_code = 'US'\nunion all\nselect email\nfrom sales.customer\nwhere balance > 100;\n"
        );
        assert_eq!(
            format_sql("select customer_id from sales.orders where status = 'paid' intersect select customer_id from sales.orders where status = 'shipped'", 80, false)
            .unwrap(),
            "select customer_id\nfrom sales.orders\nwhere status = 'paid'\nintersect\nselect customer_id\nfrom sales.orders\nwhere status = 'shipped';\n"
        );
    }

    #[test]
    fn formats_case_arms_and_end_on_their_own_lines() {
        assert_eq!(
            format_sql("select display_name, case when balance >= 200 then 'high' when balance >= 100 then 'medium' else 'low' end as tier from sales.customer", 80, false)
            .unwrap(),
            "select\n  display_name,\n  case\n    when balance >= 200 then 'high'\n    when balance >= 100 then 'medium'\n    else 'low'\n  end as tier\nfrom sales.customer;\n"
        );
    }

    #[test]
    fn uppercases_case_expression_keywords() {
        assert_eq!(
            format_sql(
                "select case status when 'active' then 1 else 0 end from users",
                80,
                true
            )
            .unwrap(),
            "SELECT CASE status WHEN 'active' THEN 1 ELSE 0 END\nFROM users;\n"
        );
    }

    #[test]
    fn preserves_simple_case_selector_when_formatting_arms() {
        assert_eq!(
            format_sql(
                "select case status when 'active' then 1 else 0 end from users",
                30,
                false
            )
            .unwrap(),
            "select\n  case status\n    when 'active' then 1\n    else 0\n  end\nfrom users;\n"
        );
    }

    #[test]
    fn formats_subqueries_in_from() {
        assert_eq!(
            format_sql("select * from (select country_code, display_name, balance, row_number() over (partition by country_code order by balance desc) as rn from sales.customer) t where rn <= 3", 80, false)
            .unwrap(),
            "select *\nfrom (\n  select\n    country_code,\n    display_name,\n    balance,\n    row_number() over (partition by country_code order by balance desc) as rn\n  from sales.customer\n) t\nwhere rn <= 3;\n"
        );
    }

    #[test]
    fn formats_subqueries_in_where_expressions() {
        assert_eq!(
            format_sql("select * from sales.customer where customer_id in (select customer_id from sales.order where status = 'paid')", 80, false)
            .unwrap(),
            "select *\nfrom sales.customer\nwhere customer_id in (\n  select customer_id\n  from sales.order\n  where status = 'paid'\n);\n"
        );
    }

    #[test]
    fn indents_subqueries_in_projections() {
        assert_eq!(
            format_sql("select customer_id, (select count(*) from sales.order o where o.customer_id = c.customer_id) as order_count from sales.customer c", 80, false)
            .unwrap(),
            "select\n  customer_id,\n  (\n    select count(*)\n    from sales.order o\n    where o.customer_id = c.customer_id\n  ) as order_count\nfrom sales.customer c;\n"
        );
    }

    #[test]
    fn formats_lateral_subqueries_with_query_indentation() {
        assert_eq!(
            format_sql("select c.customer_id, recent.order_id, recent.total_cents from sales.customer c left join lateral (select order_id, total_cents from sales.order o where o.customer_id = c.customer_id order by placed_at desc limit 1) recent on true", 80, false)
            .unwrap(),
            "select\n  c.customer_id,\n  recent.order_id,\n  recent.total_cents\nfrom sales.customer c\n  left join lateral (\n    select\n      order_id,\n      total_cents\n    from sales.order o\n    where o.customer_id = c.customer_id\n    order by placed_at desc\n    limit 1\n  ) recent\n    on true;\n"
        );
    }

    #[test]
    fn formats_with_clauses_and_multiple_ctes() {
        assert_eq!(
            format_sql("with paid_orders as (select customer_id, sum(total_cents) as spent from sales.orders where status = 'paid' group by customer_id) select c.display_name, coalesce(p.spent, 0) as spent from sales.customer c left join paid_orders p using (customer_id) order by spent desc", 80, false)
            .unwrap(),
            "with paid_orders as (\n  select\n    customer_id,\n    sum(total_cents) as spent\n  from sales.orders\n  where status = 'paid'\n  group by customer_id\n)\nselect\n  c.display_name,\n  coalesce(p.spent, 0) as spent\nfrom sales.customer c\n  left join paid_orders p using (customer_id)\norder by spent desc;\n"
        );
        assert_eq!(
            format_sql("with d as (select distinct occurred from sales.event_log), g as (select occurred, occurred - (row_number() over (order by occurred))::int as grp from d) select min(occurred) as start_day, max(occurred) as end_day, count(*) as streak from g group by grp order by start_day", 80, false)
            .unwrap(),
            "with d as (\n  select distinct occurred\n  from sales.event_log\n),\ng as (\n  select\n    occurred,\n    occurred - (row_number() over (order by occurred))::int as grp\n  from d\n)\nselect\n  min(occurred) as start_day,\n  max(occurred) as end_day,\n  count(*) as streak\nfrom g\ngroup by grp\norder by start_day;\n"
        );
    }

    #[test]
    fn formats_multiple_ctes_with_materialization_modifiers() {
        for (modifier, uppercase, expected_header) in [
            ("materialized", false, "),\ny as materialized ("),
            ("not materialized", true, "),\ny AS NOT MATERIALIZED ("),
        ] {
            let input = format!("with x as (select 1), y as {modifier} (select 2) select * from y");
            let formatter =
                SqlFormatter::with_options(FormatOptions::default().uppercase(uppercase));
            let formatted = formatter.format(&input).unwrap();

            assert!(
                formatted.starts_with(if uppercase {
                    "WITH x AS ("
                } else {
                    "with x as ("
                }),
                "{formatted}"
            );
            assert!(formatted.contains(expected_header), "{formatted}");
            assert_eq!(formatter.format(&formatted).unwrap(), formatted);
        }
    }

    #[test]
    fn formats_recursive_ctes() {
        assert_eq!(
            format_sql("with recursive counter(n) as (select 1 union all select n + 1 from counter where n < 10) select n from counter", 80, false)
            .unwrap(),
            "with recursive counter(n) as (\n  select 1\n  union all\n  select n + 1\n  from counter\n  where n < 10\n)\nselect n\nfrom counter;\n"
        );
    }

    #[test]
    fn formats_create_statement_queries_with_select_rules() {
        assert_eq!(
            format_sql("create materialized view if not exists sales.mv_customer_totals as select c.customer_id, c.display_name, coalesce(sum(o.total_cents), 0) as spent from sales.customer c left join sales.orders o on o.customer_id = c.customer_id group by c.customer_id, c.display_name with no data", 80, false)
            .unwrap(),
            "create materialized view if not exists sales.mv_customer_totals as\nselect\n  c.customer_id,\n  c.display_name,\n  coalesce(sum(o.total_cents), 0) as spent\nfrom sales.customer c\n  left join sales.orders o on o.customer_id = c.customer_id\ngroup by c.customer_id, c.display_name\nwith no data;\n"
        );
    }

    #[test]
    fn formats_prepared_queries_with_select_rules() {
        assert_eq!(
            format_sql("prepare query as select a,b from t", 80, false).unwrap(),
            "prepare query as\nselect\n  a,\n  b\nfrom t;\n"
        );
    }
}
