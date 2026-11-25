use std::error::Error;
use std::io::{self, Read, Write};
use std::process::ExitCode;

use getopts::Options;
use sqlfmt::{FormatLayout, FormatOptions, SqlFormatter};
use sxp::ColorChoice;
use sxp::cli::args;
use termcolor::StandardStream;

mod color;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args = args()?;
    let opts = opts();
    let matches = opts.parse(&args[1..])?;

    if matches.opt_present("help") {
        usage(&opts);
        return Ok(());
    }

    if matches.opt_present("version") {
        println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    match matches.free.first().map(String::as_str).unwrap_or("format") {
        "split" => split(&matches),
        "format" => format(&matches),
        command => Err(format!("unknown command {command:?}").into()),
    }
}

fn format(matches: &getopts::Matches) -> Result<(), Box<dyn Error>> {
    let width = matches.opt_str("width");
    let compact = matches.opt_present("compact");
    let uppercase = matches.opt_present("uppercase");
    let color_specs = matches.opt_strs("colors");
    let preserve_comments = matches.opt_present("preserve-comments");

    let width = matches
        .opt_get::<usize>("width")
        .map_err(|_| format!("invalid width {:?}", width.as_deref().unwrap_or_default()))?
        .unwrap_or(80);
    if width == 0 {
        return Err("width must be greater than zero".into());
    }
    let choice = match matches.opt_str("color").as_deref() {
        None => ColorChoice::Auto,
        Some(mode) => mode.parse()?,
    };
    let color_choice = sxp::color::resolve(choice);
    let mut colors = color::Colors::default();
    for spec in color_specs {
        colors.apply(spec.parse()?);
    }

    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;

    let options = FormatOptions::default()
        .width(width)
        .uppercase(uppercase)
        .preserve_comments(preserve_comments)
        .layout(if compact {
            FormatLayout::Compact
        } else {
            FormatLayout::Pretty
        });
    let formatter = SqlFormatter::with_options(options);
    let formatted = formatter.format(&input)?;
    let stdout = StandardStream::stdout(color_choice);
    let mut out = stdout.lock();
    color::write_sql(&formatted, &mut out, &colors)?;
    Ok(())
}

fn split(matches: &getopts::Matches) -> Result<(), Box<dyn Error>> {
    if matches.opt_present("width")
        || matches.opt_present("compact")
        || matches.opt_present("uppercase")
        || matches.opt_present("color")
        || matches.opt_present("colors")
        || matches.opt_present("preserve-comments")
    {
        return Err("--width, --compact, --uppercase, --color, --colors, and --preserve-comments can only be used with format".into());
    }

    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;

    let stdout = io::stdout();
    let mut out = stdout.lock();
    for statement in pg_query::split_with_parser(&input)?.iter() {
        out.write_all(statement.trim().as_bytes())?;
        out.write_all(b"\0")?;
    }
    out.flush()?;
    Ok(())
}

fn opts() -> Options {
    let mut opts = Options::new();
    opts.optflag("h", "help", "Print this help message");
    opts.optflag("V", "version", "Print version information");
    opts.optopt("w", "width", "Maximum line width for format", "COLUMNS");
    opts.optflag("c", "compact", "Print each formatted statement on one line");
    opts.optflag("U", "uppercase", "Uppercase SQL keywords");
    opts.optflag("", "preserve-comments", "Preserve comments in the output");
    opts.optopt(
        "",
        "color",
        "When to colorize output: auto, always, or never",
        "WHEN",
    );
    opts.optmulti(
        "",
        "colors",
        "Color for an element: TYPE:ATTRIBUTE:VALUE or TYPE:none (types: keyword, string)",
        "SPEC",
    );
    opts
}

fn usage(opts: &Options) {
    let brief = "Format SQL\n\nUsage:\n    sqlfmt [options] COMMAND\n\nCommands:\n    format   Pretty-print SQL from stdin\n    split    Read SQL statements from stdin and print them terminated by null bytes";
    println!("{}", opts.usage(brief));
}
