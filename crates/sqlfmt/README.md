# sqlfmt

A tool for formatting and splitting SQL statements.

```
$ sqlfmt -h
Format SQL

Usage:
    sqlfmt [options] COMMAND

Commands:
    format   Pretty-print SQL from stdin
    split    Read SQL statements from stdin and print them terminated by null bytes

Options:
    -h, --help          Print this help message
    -V, --version       Print version information
    -w, --width COLUMNS Maximum line width for format
    -c, --compact       Print each formatted statement on one line
    -U, --uppercase     Uppercase SQL keywords
        --preserve-comments
                        Preserve comments in the output
        --color WHEN    When to colorize output: auto, always, or never
        --colors SPEC   Color for an element: TYPE:ATTRIBUTE:VALUE or
                        TYPE:none (types: keyword, string)
```

## Formatting

`sqlfmt format` reads SQL from standard input and pretty-prints it
to standard output. The `format` command is the default and can be
omitted: `sqlfmt < query.sql` does what we would expect.

```console
$ sqlfmt format --width 100 < query.sql
$ sqlfmt format --compact --uppercase < query.sql
$ sqlfmt format --preserve-comments < query.sql
$ sqlfmt format --colors keyword:fg:12 < query.sql
```

## Splitting

`sqlfmt split` reads SQL statements from standard input, splits them with the
PostgreSQL parser, and prints each statement terminated by a null byte.

Pair it with `xargs -0` to pass statements to `sxp sql`:

```console
$ sqlfmt split < schema.sql | xargs -0 -n1 sh -c 'printf %s "$1" | sxp sql' _
```

Or use a loop to avoid spawning a shell for each statement:

```sh
sqlfmt split < schema.sql | while IFS= read -r -d '' stmt; do
  printf %s "$stmt" | sxp sql
done
```
