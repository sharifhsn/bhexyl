#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{self, IsTerminal, Seek, SeekFrom, Write};
use std::num::{NonZeroI64, NonZeroU64};
use std::path::PathBuf;

use hexyl::colors::{ColorPalette, COLOR_RESET_BYTES};
use hexyl::engine::{
    Base, BorderStyle, CharacterTable, ColorScheme, Endianness, FormatConfig,
};
use hexyl::runner::{default_io_mode, run_include, run_regular_file, run_streaming};
use hexyl::{palette_from_env, Input};
use lexopt::prelude::*;
use terminal_size::terminal_size;

const DEFAULT_BLOCK_SIZE: i64 = 512;
const HEX_PREFIX: &str = "0x";
const VERSION_STR: &str = "hexyl 0.17.0\n";

const HELP_STR: &str = "A command-line hex viewer\n\n\
Usage: hexyl [OPTIONS] [FILE]\n\n\
Arguments:\n  [FILE]  The file to display. If no FILE argument is given, read from STDIN.\n\n\
Options:\n  \
-n, --length <N>             Only read N bytes from the input [aliases: -c, --bytes, -l]\n  \
-s, --skip <N>               Skip the first N bytes of the input\n      \
--block-size <SIZE>      Sets the size of the `block` unit to SIZE [default: 512]\n  \
-v, --no-squeezing           Displays all input data\n      \
--color <WHEN>           When to use colors [default: always] [possible values: always, auto, never, force]\n      \
--border <STYLE>         Whether to draw a border [default: unicode] [possible values: unicode, ascii, none]\n  \
-p, --plain                  Display output with --no-characters, --no-position, --border=none, and --color=never\n      \
--no-characters          Do not show the character panel on the right\n  \
-C, --characters             Show the character panel on the right\n      \
--character-table <FMT>  Defines how bytes are mapped to characters [default: default]\n      \
--color-scheme <FMT>     Defines the color scheme [default: default] [possible values: default, gradient]\n  \
-P, --no-position            Whether to display the position panel on the left\n  \
-o, --display-offset <N>     Add N bytes to the displayed file position [default: 0]\n      \
--panels <N>             Sets the number of hex data panels to be displayed\n  \
-g, --group-size <N>         Number of bytes/octets grouped together [default: 1] [possible values: 1, 2, 4, 8]\n      \
--endianness <FORMAT>    Little or big endian format [default: big] [possible values: little, big]\n  \
-b, --base <B>               Sets the base used for the bytes [default: hexadecimal]\n      \
--terminal-width <N>     Sets the number of terminal columns to be displayed\n      \
--print-color-table      Print a table showing how different types of bytes are colored\n  \
-i, --include                Output in C include file style\n      \
--completion <SHELL>     Show shell completion for a certain shell\n  \
-h, --help                   Print help\n  \
-V, --version                Print version\n";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ColorWhen {
    #[default]
    Always,
    Auto,
    Never,
    Force,
}

#[derive(Clone, Copy, Debug, Default, Hash, Eq, Ord, PartialEq, PartialOrd)]
pub struct NonNegativeI64(i64);

impl NonNegativeI64 {
    pub fn new(x: i64) -> Option<Self> {
        if x.is_negative() {
            None
        } else {
            Some(Self(x))
        }
    }

    pub fn into_inner(self) -> i64 {
        self.0
    }
}

impl From<NonNegativeI64> for u64 {
    fn from(x: NonNegativeI64) -> u64 {
        u64::try_from(x.0).expect("NonNegativeI64 must be non-negative")
    }
}

#[derive(Clone, Copy, Debug, Default, Hash, Eq, Ord, PartialEq, PartialOrd)]
pub struct PositiveI64(i64);

impl PositiveI64 {
    pub fn new(x: i64) -> Option<Self> {
        if x < 1 {
            None
        } else {
            Some(Self(x))
        }
    }

    pub fn into_inner(self) -> i64 {
        self.0
    }
}

impl From<PositiveI64> for u64 {
    fn from(x: PositiveI64) -> u64 {
        u64::try_from(x.0).expect("PositiveI64 must be positive")
    }
}

#[derive(Debug, PartialEq)]
enum Unit {
    Byte,
    Kilobyte,
    Megabyte,
    Gigabyte,
    Terabyte,
    Kibibyte,
    Mebibyte,
    Gibibyte,
    Tebibyte,
    Block { custom_size: Option<NonZeroI64> },
}

impl Unit {
    const fn get_multiplier(self) -> i64 {
        match self {
            Self::Byte => 1,
            Self::Kilobyte => 1000,
            Self::Megabyte => 1_000_000,
            Self::Gigabyte => 1_000_000_000,
            Self::Terabyte => 1_000_000_000_000,
            Self::Kibibyte => 1 << 10,
            Self::Mebibyte => 1 << 20,
            Self::Gibibyte => 1 << 30,
            Self::Tebibyte => 1 << 40,
            Self::Block {
                custom_size: Some(size),
            } => size.get(),
            Self::Block { custom_size: None } => DEFAULT_BLOCK_SIZE,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum ByteOffsetKind {
    ForwardFromBeginning,
    ForwardFromLastOffset,
    BackwardFromEnd,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct ByteOffset {
    value: NonNegativeI64,
    kind: ByteOffsetKind,
}

impl ByteOffset {
    fn assume_forward_offset_from_start(&self) -> Result<NonNegativeI64, &'static str> {
        match self.kind {
            ByteOffsetKind::ForwardFromBeginning | ByteOffsetKind::ForwardFromLastOffset => {
                Ok(self.value)
            }
            ByteOffsetKind::BackwardFromEnd => {
                Err("negative offset specified, but only positive offsets are accepted")
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ByteOffsetParseError {
    Empty,
    EmptyAfterSign,
    SignFoundAfterHexPrefix(char),
    InvalidNumAndUnit(String),
    EmptyWithUnit(String),
    InvalidUnit(String),
    ParseNum(std::num::ParseIntError),
    UnitMultiplicationOverflow,
}

fn process_sign_of(n: &str) -> Result<(&str, ByteOffsetKind), ByteOffsetParseError> {
    use ByteOffsetParseError::*;
    let mut chars = n.chars();
    match chars.next() {
        Some('+') => {
            if chars.as_str().is_empty() {
                Err(EmptyAfterSign)
            } else {
                Ok((chars.as_str(), ByteOffsetKind::ForwardFromLastOffset))
            }
        }
        Some('-') => {
            if chars.as_str().is_empty() {
                Err(EmptyAfterSign)
            } else {
                Ok((chars.as_str(), ByteOffsetKind::BackwardFromEnd))
            }
        }
        None => Err(Empty),
        _ => Ok((n, ByteOffsetKind::ForwardFromBeginning)),
    }
}

fn try_parse_as_hex_number(n: &str) -> Option<Result<i64, ByteOffsetParseError>> {
    use ByteOffsetParseError::*;
    n.strip_prefix(HEX_PREFIX).map(|num| {
        let mut chars = num.chars();
        match chars.next() {
            Some(c @ ('+' | '-')) => {
                return if chars.as_str().is_empty() {
                    Err(EmptyAfterSign)
                } else {
                    Err(SignFoundAfterHexPrefix(c))
                };
            }
            _ => (),
        }
        i64::from_str_radix(num, 16).map_err(ParseNum)
    })
}

fn extract_num_and_unit_from(n: &str) -> Result<(i64, Unit), ByteOffsetParseError> {
    use ByteOffsetParseError::*;
    if n.is_empty() {
        return Err(Empty);
    }
    match n.chars().position(|c| !c.is_ascii_digit()) {
        Some(unit_begin_idx) => {
            let (num_s, raw_unit) = n.split_at(unit_begin_idx);
            let unit = match raw_unit.to_ascii_lowercase().as_str() {
                "" => Unit::Byte,
                "kb" => Unit::Kilobyte,
                "mb" => Unit::Megabyte,
                "gb" => Unit::Gigabyte,
                "tb" => Unit::Terabyte,
                "kib" => Unit::Kibibyte,
                "mib" => Unit::Mebibyte,
                "gib" => Unit::Gibibyte,
                "tib" => Unit::Tebibyte,
                "block" | "blocks" => Unit::Block { custom_size: None },
                _ => {
                    return if num_s.is_empty() {
                        Err(InvalidNumAndUnit(raw_unit.to_string()))
                    } else {
                        Err(InvalidUnit(raw_unit.to_string()))
                    };
                }
            };
            let num = num_s.parse::<i64>().map_err(|e| {
                if num_s.is_empty() {
                    EmptyWithUnit(raw_unit.to_owned())
                } else {
                    ParseNum(e)
                }
            })?;
            Ok((num, unit))
        }
        None => {
            let num = n.parse::<i64>().map_err(ParseNum)?;
            Ok((num, Unit::Byte))
        }
    }
}

fn parse_byte_offset(n: &str, block_size: PositiveI64) -> Result<ByteOffset, ByteOffsetParseError> {
    use ByteOffsetParseError::*;
    let (n, kind) = process_sign_of(n)?;
    let into_bo = |value| {
        Ok(ByteOffset {
            value: NonNegativeI64::new(value).unwrap(),
            kind,
        })
    };

    if let Some(hex_num) = try_parse_as_hex_number(n) {
        return hex_num.and_then(into_bo);
    }

    let (num, mut unit) = extract_num_and_unit_from(n)?;
    if let Unit::Block { custom_size: None } = unit {
        unit = Unit::Block {
            custom_size: NonZeroI64::new(block_size.into_inner()),
        };
    }

    num.checked_mul(unit.get_multiplier())
        .ok_or(UnitMultiplicationOverflow)
        .and_then(into_bo)
}

struct Opt {
    file: Option<PathBuf>,
    length: Option<String>,
    skip: Option<String>,
    block_size: String,
    no_squeezing: bool,
    color: Option<ColorWhen>,
    border: Option<BorderStyle>,
    plain: bool,
    no_characters: bool,
    character_table: CharacterTable,
    color_scheme: ColorScheme,
    no_position: bool,
    display_offset: String,
    panels: Option<String>,
    group_size: u8,
    endianness: Option<Endianness>,
    little_endian_flag: bool,
    base: String,
    terminal_width: Option<NonZeroU64>,
    print_color_table: bool,
    include_mode: bool,
    completion: Option<String>,
    show_help: bool,
    show_version: bool,
}

fn parse_short_val(parser: &mut lexopt::Parser) -> Result<String, String> {
    let raw = parser
        .value()
        .map_err(|e| e.to_string())?
        .string()
        .map_err(|e| e.to_string())?;
    Ok(raw.strip_prefix('=').unwrap_or(&raw).to_owned())
}

fn parse_long_val(parser: &mut lexopt::Parser) -> Result<String, String> {
    parser
        .value()
        .map_err(|e| e.to_string())?
        .string()
        .map_err(|e| e.to_string())
}

fn parse_cli() -> Result<Opt, String> {
    let mut opt = Opt {
        file: None,
        length: None,
        skip: None,
        block_size: DEFAULT_BLOCK_SIZE.to_string(),
        no_squeezing: false,
        color: None,
        border: None,
        plain: false,
        no_characters: false,
        character_table: CharacterTable::Default,
        color_scheme: ColorScheme::Default,
        no_position: false,
        display_offset: "0".to_string(),
        panels: None,
        group_size: 1,
        endianness: None,
        little_endian_flag: false,
        base: "hexadecimal".to_string(),
        terminal_width: None,
        print_color_table: false,
        include_mode: false,
        completion: None,
        show_help: false,
        show_version: false,
    };

    let mut parser = lexopt::Parser::from_env();
    while let Some(arg) = parser.next().map_err(|e| e.to_string())? {
        match arg {
            Short('h') | Long("help") => opt.show_help = true,
            Short('V') | Long("version") => opt.show_version = true,
            Short('v') | Long("no-squeezing") => opt.no_squeezing = true,
            Short('p') | Long("plain") => opt.plain = true,
            Long("no-characters") => opt.no_characters = true,
            Short('C') | Long("characters") => opt.no_characters = false,
            Short('P') | Long("no-position") => opt.no_position = true,
            Long("print-color-table") => opt.print_color_table = true,
            Short('i') | Long("include") => opt.include_mode = true,
            Short('e') => {
                opt.little_endian_flag = true;
                opt.endianness = None;
            }
            Short('n') | Short('c') | Short('l') => {
                if opt.length.is_some() {
                    return Err("length option specified multiple times".to_string());
                }
                opt.length = Some(parse_short_val(&mut parser)?);
            }
            Long("length") | Long("bytes") => {
                if opt.length.is_some() {
                    return Err("--length/--bytes specified multiple times".to_string());
                }
                opt.length = Some(parse_long_val(&mut parser)?);
            }
            Short('s') => opt.skip = Some(parse_short_val(&mut parser)?),
            Long("skip") => opt.skip = Some(parse_long_val(&mut parser)?),
            Long("block-size") => opt.block_size = parse_long_val(&mut parser)?,
            Long("color") => {
                let v = parse_long_val(&mut parser)?;
                opt.color = Some(match v.as_str() {
                    "always" => ColorWhen::Always,
                    "auto" => ColorWhen::Auto,
                    "never" => ColorWhen::Never,
                    "force" => ColorWhen::Force,
                    _ => return Err(format!("invalid value '{v}' for --color")),
                });
            }
            Long("border") => {
                let v = parse_long_val(&mut parser)?;
                opt.border = Some(match v.as_str() {
                    "unicode" => BorderStyle::Unicode,
                    "ascii" => BorderStyle::Ascii,
                    "none" => BorderStyle::None,
                    _ => return Err(format!("invalid value '{v}' for --border")),
                });
            }
            Long("character-table") => {
                let v = parse_long_val(&mut parser)?;
                opt.character_table = match v.as_str() {
                    "default" => CharacterTable::Default,
                    "ascii" => CharacterTable::Ascii,
                    "codepage-1047" => CharacterTable::CP1047,
                    "codepage-437" => CharacterTable::CP437,
                    "braille" => CharacterTable::Braille,
                    _ => return Err(format!("invalid value '{v}' for --character-table")),
                };
            }
            Long("color-scheme") => {
                let v = parse_long_val(&mut parser)?;
                opt.color_scheme = match v.as_str() {
                    "default" => ColorScheme::Default,
                    "gradient" => ColorScheme::Gradient,
                    _ => return Err(format!("invalid value '{v}' for --color-scheme")),
                };
            }
            Short('o') => opt.display_offset = parse_short_val(&mut parser)?,
            Long("display-offset") => opt.display_offset = parse_long_val(&mut parser)?,
            Long("panels") => opt.panels = Some(parse_long_val(&mut parser)?),
            Short('g') => {
                let v = parse_short_val(&mut parser)?;
                opt.group_size = match v.as_str() {
                    "1" => 1,
                    "2" => 2,
                    "4" => 4,
                    "8" => 8,
                    _ => return Err(format!("invalid value '{v}' for --group-size")),
                };
            }
            Long("group-size") | Long("groupsize") => {
                let v = parse_long_val(&mut parser)?;
                opt.group_size = match v.as_str() {
                    "1" => 1,
                    "2" => 2,
                    "4" => 4,
                    "8" => 8,
                    _ => return Err(format!("invalid value '{v}' for --group-size")),
                };
            }
            Long("endianness") => {
                let v = parse_long_val(&mut parser)?;
                opt.endianness = Some(match v.as_str() {
                    "big" => Endianness::Big,
                    "little" => Endianness::Little,
                    _ => return Err(format!("invalid value '{v}' for --endianness")),
                });
                opt.little_endian_flag = false;
            }
            Short('b') => opt.base = parse_short_val(&mut parser)?,
            Long("base") => opt.base = parse_long_val(&mut parser)?,
            Long("terminal-width") => {
                let v = parse_long_val(&mut parser)?;
                let parsed = v
                    .parse::<NonZeroU64>()
                    .map_err(|_| format!("invalid value '{v}' for --terminal-width"))?;
                opt.terminal_width = Some(parsed);
            }
            Long("completion") => opt.completion = Some(parse_long_val(&mut parser)?),
            Value(val) => {
                if opt.file.is_some() {
                    return Err("unexpected positional argument".to_string());
                }
                opt.file = Some(PathBuf::from(val));
            }
            _ => return Err(arg.unexpected().to_string()),
        }
    }

    if opt.panels.is_some() && opt.terminal_width.is_some() {
        return Err("--panels and --terminal-width cannot be used together".to_string());
    }
    if opt.include_mode && (opt.endianness.is_some() || opt.little_endian_flag) {
        return Err("--include cannot be used with --endianness or -e".to_string());
    }

    Ok(opt)
}

fn print_color_table(palette: &ColorPalette) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    let mut buf = Vec::with_capacity(512);
    buf.extend_from_slice(b"hexyl color reference:\n\n");
    buf.extend_from_slice(palette.null.as_slice());
    buf.extend_from_slice("⋄ NULL bytes (0x00)\n".as_bytes());
    buf.extend_from_slice(COLOR_RESET_BYTES);
    buf.extend_from_slice(palette.ascii_printable.as_slice());
    buf.extend_from_slice(b"a ASCII printable characters (0x20 - 0x7E)\n");
    buf.extend_from_slice(COLOR_RESET_BYTES);
    buf.extend_from_slice(palette.ascii_whitespace.as_slice());
    buf.extend_from_slice(b"_ ASCII whitespace (0x09 - 0x0D, 0x20)\n");
    buf.extend_from_slice(COLOR_RESET_BYTES);
    buf.extend_from_slice(palette.ascii_other.as_slice());
    buf.extend_from_slice("• ASCII control characters (except NULL and whitespace)\n".as_bytes());
    buf.extend_from_slice(COLOR_RESET_BYTES);
    buf.extend_from_slice(palette.nonascii.as_slice());
    buf.extend_from_slice("× Non-ASCII bytes (0x80 - 0xFF)\n".as_bytes());
    buf.extend_from_slice(COLOR_RESET_BYTES);
    stdout.write_all(&buf)?;
    stdout.flush()
}

fn print_completion(shell: &str) -> Result<(), String> {
    let text: &[u8] = match shell {
        "bash" => b"_hexyl() { COMPREPLY=($(compgen -W \"-n --length -c --bytes -s --skip --block-size -v --no-squeezing --color --border -p --plain --no-characters -C --characters --character-table --color-scheme -P --no-position -o --display-offset --panels -g --group-size --endianness -b --base --terminal-width --print-color-table -i --include --completion -h --help -V --version\" -- \"${COMP_WORDS[COMP_CWORD]}\")); }\ncomplete -F _hexyl -o default hexyl\n",
        "zsh" => b"#compdef hexyl\n_hexyl() { _arguments '*:file:_files'; }\ncompdef _hexyl hexyl\n",
        "fish" => b"complete -c hexyl -s n -l length -d 'Only read N bytes'\ncomplete -c hexyl -s s -l skip -d 'Skip N bytes'\ncomplete -c hexyl -s p -l plain -d 'Plain output'\n",
        "powershell" => b"Register-ArgumentCompleter -Native -CommandName 'hexyl' -ScriptBlock { param($w,$a,$p) }\n",
        "elvish" => b"set edit:completion:arg-completer[hexyl] = {|@w| }\n",
        _ => return Err(format!("unsupported shell '{shell}' for --completion")),
    };
    let mut stdout = io::stdout().lock();
    if let Err(e) = stdout.write_all(text) {
        if e.kind() != io::ErrorKind::BrokenPipe {
            return Err(e.to_string());
        }
    }
    Ok(())
}

fn stdout_supports_color() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    if !io::stdout().is_terminal() {
        return false;
    }
    if let Ok(term) = std::env::var("TERM") {
        if term == "dumb" {
            return false;
        }
    }
    true
}

fn run() -> Result<(), (i32, String)> {
    let opt = parse_cli().map_err(|e| (2, e))?;

    if opt.show_help {
        let _ = io::stdout().write_all(HELP_STR.as_bytes());
        return Ok(());
    }
    if opt.show_version {
        let _ = io::stdout().write_all(VERSION_STR.as_bytes());
        return Ok(());
    }

    let palette = palette_from_env();

    if opt.print_color_table {
        if let Err(e) = print_color_table(&palette) {
            if e.kind() != io::ErrorKind::BrokenPipe {
                return Err((1, e.to_string()));
            }
        }
        return Ok(());
    }

    if let Some(ref sh) = opt.completion {
        return print_completion(sh).map_err(|e| (2, e));
    }

    // Parse block_size
    if let Some(hex_num) = try_parse_as_hex_number(&opt.block_size) {
        return match hex_num.ok().and_then(PositiveI64::new) {
            Some(_) => Ok(()),
            None => Err((1, "block size argument must be positive".to_string())),
        };
    }
    let (bs_num, bs_unit) = extract_num_and_unit_from(&opt.block_size)
        .map_err(|_| (1, "failed to parse --block-size".to_string()))?;
    if let Unit::Block { .. } = bs_unit {
        return Err((
            1,
            "can not use 'block(s)' as a unit to specify block size".to_string(),
        ));
    }
    let block_size = bs_num
        .checked_mul(bs_unit.get_multiplier())
        .and_then(PositiveI64::new)
        .ok_or_else(|| (1, "block size argument must be positive".to_string()))?;

    let skip_arg = opt
        .skip
        .as_deref()
        .map(|s| {
            parse_byte_offset(s, block_size)
                .map_err(|_| (1, format!("failed to parse `--skip` arg {s:?} as byte count")))
        })
        .transpose()?;

    let limit = opt
        .length
        .as_deref()
        .map(|s| {
            parse_byte_offset(s, block_size)
                .ok()
                .and_then(|b| b.assume_forward_offset_from_start().ok())
                .map(u64::from)
                .ok_or_else(|| (1, format!("failed to parse `--length` arg {s:?} as byte count")))
        })
        .transpose()?;

    let display_offset = parse_byte_offset(&opt.display_offset, block_size)
        .ok()
        .and_then(|b| b.assume_forward_offset_from_start().ok())
        .map(u64::from)
        .ok_or_else(|| {
            (
                1,
                format!(
                    "failed to parse `--display-offset` arg {:?} as byte count",
                    opt.display_offset
                ),
            )
        })?;

    let base = match opt.base.as_str() {
        "2" | "b" | "bin" | "binary" => Base::Binary,
        "8" | "o" | "oct" | "octal" => Base::Octal,
        "10" | "d" | "dec" | "decimal" => Base::Decimal,
        "16" | "x" | "hex" | "hexadecimal" => Base::Hexadecimal,
        _ => return Err((1, "invalid base".to_string())),
    };
    let base_digits: u64 = match base {
        Base::Binary => 8,
        Base::Octal | Base::Decimal => 3,
        Base::Hexadecimal => 2,
    };

    let no_color_env = std::env::var_os("NO_COLOR").is_some();
    let color_when = opt.color.unwrap_or(if opt.plain {
        ColorWhen::Never
    } else {
        ColorWhen::Always
    });
    let show_color = match color_when {
        ColorWhen::Never => false,
        ColorWhen::Always => !no_color_env,
        ColorWhen::Force => true,
        ColorWhen::Auto => stdout_supports_color(),
    };

    let border_style = opt.border.unwrap_or(if opt.plain {
        BorderStyle::None
    } else {
        BorderStyle::Unicode
    });
    let squeeze = !opt.no_squeezing;
    let show_char_panel = !opt.no_characters && !opt.plain;
    let show_position_panel = !opt.no_position && !opt.plain;

    let max_panels_fn = |tw: u64, bd: u64, gs: u64| -> u64 {
        let offset = if show_position_panel { 10 } else { 1 };
        let col_width = if show_char_panel {
            ((8 / gs) * (bd * gs + 1)) + 2 + 8
        } else {
            ((8 / gs) * (bd * gs + 1)) + 2
        };
        if (tw.saturating_sub(offset)) / col_width < 1 {
            1
        } else {
            (tw - offset) / col_width
        }
    };

    let term_w = terminal_size().map(|s| s.0 .0 as u64).unwrap_or(80);
    let gs = opt.group_size as u64;
    let panels = if opt.panels.as_deref() == Some("auto") {
        max_panels_fn(term_w, base_digits, gs)
    } else if let Some(ref p_str) = opt.panels {
        p_str
            .parse::<NonZeroU64>()
            .map(u64::from)
            .map_err(|_| (1, format!("failed to parse `--panels` arg {p_str:?}")))?
    } else if let Some(tw) = opt.terminal_width {
        max_panels_fn(tw.into(), base_digits, gs)
    } else {
        2u64.min(max_panels_fn(term_w, base_digits, gs))
    };

    let endianness = if opt.little_endian_flag {
        Endianness::Little
    } else {
        opt.endianness.unwrap_or(Endianness::Big)
    };

    let stdin = io::stdin();
    let mut input = match &opt.file {
        Some(filename) if filename.as_os_str() != "-" => {
            if filename.is_dir() {
                return Err((1, format!("'{}' is a directory.", filename.to_string_lossy())));
            }
            let file = File::open(filename).map_err(|e| (1, e.to_string()))?;
            Input::File(file)
        }
        _ => Input::Stdin(stdin.lock()),
    };

    let skip_offset = if let Some(ByteOffset { kind, value }) = skip_arg {
        let val = value.into_inner();
        let pos = match kind {
            ByteOffsetKind::ForwardFromBeginning | ByteOffsetKind::ForwardFromLastOffset => {
                SeekFrom::Current(val)
            }
            ByteOffsetKind::BackwardFromEnd => SeekFrom::End(
                val.checked_neg()
                    .ok_or_else(|| (1, "Failed to jump to the desired input position.".to_string()))?,
            ),
        };
        input.seek(pos).map_err(|_| {
            (
                1,
                "Failed to jump to the desired input position. \
                 This could be caused by a negative offset that is too large or by \
                 an input that is not seek-able (e.g. if the input comes from a pipe)."
                    .to_string(),
            )
        })?
    } else {
        0
    };

    let io_res = if opt.include_mode {
        let var_name: Option<String> = opt.file.as_ref().map(|p| {
            if p.as_os_str() == "-" {
                "stdin".to_string()
            } else {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_string()
            }
        });
        run_include(input, limit, var_name.as_deref())
    } else {
        let cfg = FormatConfig {
            show_color,
            show_char_panel,
            show_position_panel,
            border_style,
            use_squeeze: squeeze,
            panels,
            group_size: opt.group_size,
            base,
            endianness,
            character_table: opt.character_table,
            color_scheme: opt.color_scheme,
            palette,
        };

        match input {
            Input::File(ref file) => {
                let meta = file.metadata().ok();
                let is_reg = meta.as_ref().map(|m| m.is_file()).unwrap_or(false);
                let file_size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                if is_reg && file_size > 0 {
                    run_regular_file(
                        file,
                        file_size,
                        skip_offset,
                        limit,
                        skip_offset + display_offset,
                        &cfg,
                        default_io_mode(),
                    )
                } else {
                    run_streaming(input, limit, skip_offset + display_offset, &cfg)
                }
            }
            Input::Stdin(_) => run_streaming(input, limit, skip_offset + display_offset, &cfg),
        }
    };

    match io_res {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err((1, e.to_string())),
    }
}

fn main() {
    if let Err((code, msg)) = run() {
        eprintln!("Error: {msg}");
        std::process::exit(code);
    }
}
