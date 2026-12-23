#![cfg_attr(
    all(not(test), target_os = "linux", not(debug_assertions)),
    no_std
)]
#![cfg_attr(
    all(not(test), target_os = "linux", not(debug_assertions)),
    no_main
)]

mod colors;
mod engine;
mod sys;

#[cfg(test)]
mod tests;

use core::num::NonZeroI64;

use crate::colors::{
    parse_color_seq, ColorPalette, ColorSeq, COLOR_RESET_BYTES, DEFAULT_COLOR_ASCII_OTHER,
    DEFAULT_COLOR_ASCII_PRINTABLE, DEFAULT_COLOR_ASCII_WHITESPACE, DEFAULT_COLOR_NONASCII,
    DEFAULT_COLOR_NULL, DEFAULT_COLOR_OFFSET,
};
use crate::engine::{
    Base, BorderStyle, CharacterTable, ColorScheme, Endianness, FormatConfig,
};
use crate::sys::{
    close, errno, fstat_fd, getenv_bytes, is_dir, is_reg, lseek, open, run_include_fd,
    run_mmap_file, run_streaming_fd, skip_by_reading, stdout_supports_color, terminal_cols,
    write_all_fd, EPIPE, ESPIPE, O_RDONLY, SEEK_CUR, SEEK_END, STDERR_FD, STDIN_FD, STDOUT_FD,
};

#[cfg(all(not(test), target_os = "linux", not(debug_assertions)))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    unsafe { sys::_exit(1) }
}

const DEFAULT_BLOCK_SIZE: i64 = 512;
const HEX_PREFIX: &str = "0x";
const VERSION_STR: &[u8] = b"hexyl 0.17.0\n";

const HELP_STR: &[u8] = b"A command-line hex viewer\n\n\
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
        x.0 as u64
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
        x.0 as u64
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
    fn assume_forward_offset_from_start(&self) -> Result<NonNegativeI64, ()> {
        match self.kind {
            ByteOffsetKind::ForwardFromBeginning | ByteOffsetKind::ForwardFromLastOffset => {
                Ok(self.value)
            }
            ByteOffsetKind::BackwardFromEnd => Err(()),
        }
    }
}

#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
enum ByteOffsetParseError {
    Empty,
    EmptyAfterSign,
    SignFoundAfterHexPrefix(char),
    InvalidNumAndUnit(String),
    EmptyWithUnit(String),
    InvalidUnit(String),
    ParseNum(core::num::ParseIntError),
    UnitMultiplicationOverflow,
}

#[cfg(not(test))]
#[derive(Clone, Debug, Eq, PartialEq)]
enum ByteOffsetParseError {
    Empty,
    EmptyAfterSign,
    SignFoundAfterHexPrefix,
    InvalidNumAndUnit,
    EmptyWithUnit,
    InvalidUnit,
    ParseNum,
    UnitMultiplicationOverflow,
}

fn eq_ascii_ci(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn process_sign_of(n: &str) -> Result<(&str, ByteOffsetKind), ByteOffsetParseError> {
    use ByteOffsetParseError::*;
    let bytes = n.as_bytes();
    if bytes.is_empty() {
        return Err(Empty);
    }
    match bytes[0] {
        b'+' => {
            if bytes.len() == 1 {
                Err(EmptyAfterSign)
            } else {
                Ok((&n[1..], ByteOffsetKind::ForwardFromLastOffset))
            }
        }
        b'-' => {
            if bytes.len() == 1 {
                Err(EmptyAfterSign)
            } else {
                Ok((&n[1..], ByteOffsetKind::BackwardFromEnd))
            }
        }
        _ => Ok((n, ByteOffsetKind::ForwardFromBeginning)),
    }
}

fn try_parse_as_hex_number(n: &str) -> Option<Result<i64, ByteOffsetParseError>> {
    use ByteOffsetParseError::*;
    n.strip_prefix(HEX_PREFIX).map(|num| {
        let bytes = num.as_bytes();
        if let Some(&c @ (b'+' | b'-')) = bytes.first() {
            return if bytes.len() == 1 {
                Err(EmptyAfterSign)
            } else {
                #[cfg(test)]
                {
                    Err(SignFoundAfterHexPrefix(c as char))
                }
                #[cfg(not(test))]
                {
                    let _ = c;
                    Err(SignFoundAfterHexPrefix)
                }
            };
        }
        match i64::from_str_radix(num, 16) {
            Ok(v) => Ok(v),
            Err(_e) => {
                #[cfg(test)]
                {
                    Err(ParseNum(_e))
                }
                #[cfg(not(test))]
                {
                    Err(ParseNum)
                }
            }
        }
    })
}

fn extract_num_and_unit_from(n: &str) -> Result<(i64, Unit), ByteOffsetParseError> {
    use ByteOffsetParseError::*;
    if n.is_empty() {
        return Err(Empty);
    }
    let unit_idx = n.bytes().position(|b| !b.is_ascii_digit());
    match unit_idx {
        Some(idx) => {
            let (num_s, raw_unit) = n.split_at(idx);
            let unit = if raw_unit.is_empty() {
                Unit::Byte
            } else if eq_ascii_ci(raw_unit, "kb") {
                Unit::Kilobyte
            } else if eq_ascii_ci(raw_unit, "mb") {
                Unit::Megabyte
            } else if eq_ascii_ci(raw_unit, "gb") {
                Unit::Gigabyte
            } else if eq_ascii_ci(raw_unit, "tb") {
                Unit::Terabyte
            } else if eq_ascii_ci(raw_unit, "kib") {
                Unit::Kibibyte
            } else if eq_ascii_ci(raw_unit, "mib") {
                Unit::Mebibyte
            } else if eq_ascii_ci(raw_unit, "gib") {
                Unit::Gibibyte
            } else if eq_ascii_ci(raw_unit, "tib") {
                Unit::Tebibyte
            } else if eq_ascii_ci(raw_unit, "block") || eq_ascii_ci(raw_unit, "blocks") {
                Unit::Block { custom_size: None }
            } else {
                #[cfg(test)]
                {
                    return if num_s.is_empty() {
                        Err(InvalidNumAndUnit(raw_unit.to_string()))
                    } else {
                        Err(InvalidUnit(raw_unit.to_string()))
                    };
                }
                #[cfg(not(test))]
                {
                    return if num_s.is_empty() {
                        Err(InvalidNumAndUnit)
                    } else {
                        Err(InvalidUnit)
                    };
                }
            };
            let num = match num_s.parse::<i64>() {
                Ok(v) => v,
                Err(_e) => {
                    #[cfg(test)]
                    {
                        return if num_s.is_empty() {
                            Err(EmptyWithUnit(raw_unit.to_owned()))
                        } else {
                            Err(ParseNum(_e))
                        };
                    }
                    #[cfg(not(test))]
                    {
                        return if num_s.is_empty() {
                            Err(EmptyWithUnit)
                        } else {
                            Err(ParseNum)
                        };
                    }
                }
            };
            Ok((num, unit))
        }
        None => match n.parse::<i64>() {
            Ok(v) => Ok((v, Unit::Byte)),
            Err(_e) => {
                #[cfg(test)]
                {
                    Err(ParseNum(_e))
                }
                #[cfg(not(test))]
                {
                    Err(ParseNum)
                }
            }
        },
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

fn palette_from_env() -> ColorPalette {
    let get = |key_nul: &[u8], default: &[u8]| -> ColorSeq {
        if let Some(val) = getenv_bytes(key_nul) {
            if let Some(seq) = parse_color_seq(val) {
                return seq;
            }
        }
        ColorSeq::from_slice(default)
    };
    ColorPalette::from_seqs(
        get(b"HEXYL_COLOR_OFFSET\0", DEFAULT_COLOR_OFFSET),
        get(b"HEXYL_COLOR_NULL\0", DEFAULT_COLOR_NULL),
        get(
            b"HEXYL_COLOR_ASCII_PRINTABLE\0",
            DEFAULT_COLOR_ASCII_PRINTABLE,
        ),
        get(
            b"HEXYL_COLOR_ASCII_WHITESPACE\0",
            DEFAULT_COLOR_ASCII_WHITESPACE,
        ),
        get(b"HEXYL_COLOR_ASCII_OTHER\0", DEFAULT_COLOR_ASCII_OTHER),
        get(b"HEXYL_COLOR_NONASCII\0", DEFAULT_COLOR_NONASCII),
    )
}

fn print_color_table(palette: &ColorPalette) -> Result<(), i32> {
    let mut buf = [0u8; 512];
    let mut pos = 0usize;
    let mut push = |s: &[u8]| {
        buf[pos..pos + s.len()].copy_from_slice(s);
        pos += s.len();
    };
    push(b"hexyl color reference:\n\n");
    push(palette.null.as_slice());
    push("⋄ NULL bytes (0x00)\n".as_bytes());
    push(COLOR_RESET_BYTES);
    push(palette.ascii_printable.as_slice());
    push(b"a ASCII printable characters (0x20 - 0x7E)\n");
    push(COLOR_RESET_BYTES);
    push(palette.ascii_whitespace.as_slice());
    push(b"_ ASCII whitespace (0x09 - 0x0D, 0x20)\n");
    push(COLOR_RESET_BYTES);
    push(palette.ascii_other.as_slice());
    push("• ASCII control characters (except NULL and whitespace)\n".as_bytes());
    push(COLOR_RESET_BYTES);
    push(palette.nonascii.as_slice());
    push("× Non-ASCII bytes (0x80 - 0xFF)\n".as_bytes());
    push(COLOR_RESET_BYTES);
    write_all_fd(STDOUT_FD, &buf[..pos])
}

fn print_completion(shell: &str) -> Result<(), i32> {
    let text: &[u8] = match shell {
        "bash" => b"_hexyl() { COMPREPLY=($(compgen -W \"-n --length -c --bytes -s --skip --block-size -v --no-squeezing --color --border -p --plain --no-characters -C --characters --character-table --color-scheme -P --no-position -o --display-offset --panels -g --group-size --endianness -b --base --terminal-width --print-color-table -i --include --completion -h --help -V --version\" -- \"${COMP_WORDS[COMP_CWORD]}\")); }\ncomplete -F _hexyl -o default hexyl\n",
        "zsh" => b"#compdef hexyl\n_hexyl() { _arguments '*:file:_files'; }\ncompdef _hexyl hexyl\n",
        "fish" => b"complete -c hexyl -s n -l length -d 'Only read N bytes'\ncomplete -c hexyl -s s -l skip -d 'Skip N bytes'\ncomplete -c hexyl -s p -l plain -d 'Plain output'\n",
        "powershell" => b"Register-ArgumentCompleter -Native -CommandName 'hexyl' -ScriptBlock { param($w,$a,$p) }\n",
        "elvish" => b"set edit:completion:arg-completer[hexyl] = {|@w| }\n",
        _ => return Err(-1),
    };
    write_all_fd(STDOUT_FD, text)
}

fn eprint_msg(msg: &[u8]) {
    let _ = write_all_fd(STDERR_FD, msg);
}

struct CliOpts<'a> {
    file: Option<&'a [u8]>,
    length: Option<&'a str>,
    skip: Option<&'a str>,
    block_size: &'a str,
    no_squeezing: bool,
    color: Option<ColorWhen>,
    border: Option<BorderStyle>,
    plain: bool,
    no_characters: bool,
    character_table: CharacterTable,
    color_scheme: ColorScheme,
    no_position: bool,
    display_offset: &'a str,
    panels: Option<&'a str>,
    group_size: u8,
    endianness: Option<Endianness>,
    little_endian_flag: bool,
    base: &'a str,
    terminal_width: Option<u64>,
    print_color_table: bool,
    include_mode: bool,
    completion: Option<&'a str>,
    show_help: bool,
    show_version: bool,
}

impl<'a> CliOpts<'a> {
    fn new() -> Self {
        Self {
            file: None,
            length: None,
            skip: None,
            block_size: "512",
            no_squeezing: false,
            color: None,
            border: None,
            plain: false,
            no_characters: false,
            character_table: CharacterTable::Default,
            color_scheme: ColorScheme::Default,
            no_position: false,
            display_offset: "0",
            panels: None,
            group_size: 1,
            endianness: None,
            little_endian_flag: false,
            base: "hexadecimal",
            terminal_width: None,
            print_color_table: false,
            include_mode: false,
            completion: None,
            show_help: false,
            show_version: false,
        }
    }
}

fn parse_color_when(s: &str) -> Result<ColorWhen, &'static [u8]> {
    match s {
        "always" => Ok(ColorWhen::Always),
        "auto" => Ok(ColorWhen::Auto),
        "never" => Ok(ColorWhen::Never),
        "force" => Ok(ColorWhen::Force),
        _ => Err(b"Error: invalid value for --color\n"),
    }
}

fn parse_border_style(s: &str) -> Result<BorderStyle, &'static [u8]> {
    match s {
        "unicode" => Ok(BorderStyle::Unicode),
        "ascii" => Ok(BorderStyle::Ascii),
        "none" => Ok(BorderStyle::None),
        _ => Err(b"Error: invalid value for --border\n"),
    }
}

fn parse_char_table(s: &str) -> Result<CharacterTable, &'static [u8]> {
    match s {
        "default" => Ok(CharacterTable::Default),
        "ascii" => Ok(CharacterTable::Ascii),
        "codepage-1047" => Ok(CharacterTable::CP1047),
        "codepage-437" => Ok(CharacterTable::CP437),
        "braille" => Ok(CharacterTable::Braille),
        _ => Err(b"Error: invalid value for --character-table\n"),
    }
}

fn parse_color_scheme(s: &str) -> Result<ColorScheme, &'static [u8]> {
    match s {
        "default" => Ok(ColorScheme::Default),
        "gradient" => Ok(ColorScheme::Gradient),
        _ => Err(b"Error: invalid value for --color-scheme\n"),
    }
}

fn parse_group_size(s: &str) -> Result<u8, &'static [u8]> {
    match s {
        "1" => Ok(1),
        "2" => Ok(2),
        "4" => Ok(4),
        "8" => Ok(8),
        _ => Err(b"Error: invalid value for --group-size\n"),
    }
}

fn parse_endianness(s: &str) -> Result<Endianness, &'static [u8]> {
    match s {
        "big" => Ok(Endianness::Big),
        "little" => Ok(Endianness::Little),
        _ => Err(b"Error: invalid value for --endianness\n"),
    }
}

fn parse_args<'a>(args: &[&'a [u8]]) -> Result<CliOpts<'a>, &'static [u8]> {
    let mut opts = CliOpts::new();
    let mut i = 1usize;
    let mut positional_only = false;

    while i < args.len() {
        let raw = args[i];
        if positional_only || raw == b"-" || !raw.starts_with(b"-") {
            if opts.file.is_some() {
                return Err(b"Error: unexpected positional argument\n");
            }
            opts.file = Some(raw);
            i += 1;
            continue;
        }
        if raw == b"--" {
            positional_only = true;
            i += 1;
            continue;
        }

        let arg = core::str::from_utf8(raw).map_err(|_| b"Error: invalid UTF-8 argument\n" as &[u8])?;

        if let Some(long) = arg.strip_prefix("--") {
            let (name, eq_val) = match long.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (long, None),
            };
            let next_val = |idx: &mut usize, eq: Option<&'a str>| -> Result<&'a str, &'static [u8]> {
                if let Some(v) = eq {
                    Ok(v)
                } else {
                    *idx += 1;
                    if *idx >= args.len() {
                        return Err(b"Error: missing value for option\n");
                    }
                    core::str::from_utf8(args[*idx])
                        .map_err(|_| b"Error: invalid UTF-8 value\n" as &[u8])
                }
            };

            match name {
                "help" => opts.show_help = true,
                "version" => opts.show_version = true,
                "no-squeezing" => opts.no_squeezing = true,
                "plain" => opts.plain = true,
                "no-characters" => opts.no_characters = true,
                "characters" => opts.no_characters = false,
                "no-position" => opts.no_position = true,
                "print-color-table" => opts.print_color_table = true,
                "include" => opts.include_mode = true,
                "length" | "bytes" => {
                    if opts.length.is_some() {
                        return Err(b"Error: --length/--bytes specified multiple times\n");
                    }
                    opts.length = Some(next_val(&mut i, eq_val)?);
                }
                "skip" => opts.skip = Some(next_val(&mut i, eq_val)?),
                "block-size" => opts.block_size = next_val(&mut i, eq_val)?,
                "color" => opts.color = Some(parse_color_when(next_val(&mut i, eq_val)?)?),
                "border" => opts.border = Some(parse_border_style(next_val(&mut i, eq_val)?)?),
                "character-table" => {
                    opts.character_table = parse_char_table(next_val(&mut i, eq_val)?)?;
                }
                "color-scheme" => {
                    opts.color_scheme = parse_color_scheme(next_val(&mut i, eq_val)?)?;
                }
                "display-offset" => opts.display_offset = next_val(&mut i, eq_val)?,
                "panels" => opts.panels = Some(next_val(&mut i, eq_val)?),
                "group-size" | "groupsize" => {
                    opts.group_size = parse_group_size(next_val(&mut i, eq_val)?)?;
                }
                "endianness" => {
                    opts.endianness = Some(parse_endianness(next_val(&mut i, eq_val)?)?);
                    opts.little_endian_flag = false;
                }
                "base" => opts.base = next_val(&mut i, eq_val)?,
                "terminal-width" => {
                    let v = next_val(&mut i, eq_val)?
                        .parse::<u64>()
                        .map_err(|_| b"Error: invalid --terminal-width\n" as &[u8])?;
                    if v == 0 {
                        return Err(b"Error: --terminal-width must be non-zero\n");
                    }
                    opts.terminal_width = Some(v);
                }
                "completion" => opts.completion = Some(next_val(&mut i, eq_val)?),
                _ => return Err(b"Error: unknown option\n"),
            }
            i += 1;
            continue;
        }

        // Short options: -x, -x=val, -xval, -vp
        let short_str = &arg[1..];
        let sbytes = short_str.as_bytes();
        let mut j = 0usize;
        while j < sbytes.len() {
            let ch = sbytes[j];
            let take_val = |idx: &mut usize, j_pos: usize| -> Result<&'a str, &'static [u8]> {
                let rest = &short_str[j_pos + 1..];
                if let Some(v) = rest.strip_prefix('=') {
                    Ok(v)
                } else if !rest.is_empty() {
                    Ok(rest)
                } else {
                    *idx += 1;
                    if *idx >= args.len() {
                        return Err(b"Error: missing value for short option\n");
                    }
                    core::str::from_utf8(args[*idx])
                        .map_err(|_| b"Error: invalid UTF-8 value\n" as &[u8])
                }
            };

            match ch {
                b'h' => opts.show_help = true,
                b'V' => opts.show_version = true,
                b'v' => opts.no_squeezing = true,
                b'p' => opts.plain = true,
                b'C' => opts.no_characters = false,
                b'P' => opts.no_position = true,
                b'e' => {
                    opts.little_endian_flag = true;
                    opts.endianness = None;
                }
                b'i' => opts.include_mode = true,
                b'n' | b'c' | b'l' => {
                    if opts.length.is_some() {
                        return Err(b"Error: length option specified multiple times\n");
                    }
                    opts.length = Some(take_val(&mut i, j)?);
                    break;
                }
                b's' => {
                    opts.skip = Some(take_val(&mut i, j)?);
                    break;
                }
                b'o' => {
                    opts.display_offset = take_val(&mut i, j)?;
                    break;
                }
                b'g' => {
                    opts.group_size = parse_group_size(take_val(&mut i, j)?)?;
                    break;
                }
                b'b' => {
                    opts.base = take_val(&mut i, j)?;
                    break;
                }
                _ => return Err(b"Error: unknown short option\n"),
            }
            j += 1;
        }
        i += 1;
    }

    // Conflict checks matching clap
    if opts.panels.is_some() && opts.terminal_width.is_some() {
        return Err(b"Error: --panels and --terminal-width cannot be used together\n");
    }
    if opts.include_mode && (opts.endianness.is_some() || opts.little_endian_flag) {
        return Err(b"Error: --include cannot be used with --endianness or -e\n");
    }

    Ok(opts)
}

fn run_with_args(args: &[&[u8]]) -> i32 {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(msg) => {
            eprint_msg(msg);
            return 2;
        }
    };

    if opts.show_help {
        let _ = write_all_fd(STDOUT_FD, HELP_STR);
        return 0;
    }
    if opts.show_version {
        let _ = write_all_fd(STDOUT_FD, VERSION_STR);
        return 0;
    }

    let palette = palette_from_env();

    if opts.print_color_table {
        return match print_color_table(&palette) {
            Ok(()) => 0,
            Err(EPIPE) => 0,
            Err(_) => 1,
        };
    }

    if let Some(sh) = opts.completion {
        return match print_completion(sh) {
            Ok(()) => 0,
            Err(EPIPE) => 0,
            Err(_) => {
                eprint_msg(b"Error: unsupported shell for --completion\n");
                2
            }
        };
    }

    // Parse block_size
    if let Some(hex_num) = try_parse_as_hex_number(opts.block_size) {
        match hex_num.ok().and_then(PositiveI64::new) {
            Some(_) => return 0,
            None => {
                eprint_msg(b"Error: block size argument must be positive\n");
                return 1;
            }
        }
    }
    let (bs_num, bs_unit) = match extract_num_and_unit_from(opts.block_size) {
        Ok(v) => v,
        Err(_) => {
            eprint_msg(b"Error: failed to parse --block-size\n");
            return 1;
        }
    };
    if let Unit::Block { .. } = bs_unit {
        eprint_msg(b"Error: can not use 'block(s)' as a unit to specify block size\n");
        return 1;
    }
    let block_size = match bs_num
        .checked_mul(bs_unit.get_multiplier())
        .and_then(PositiveI64::new)
    {
        Some(v) => v,
        None => {
            eprint_msg(b"Error: block size argument must be positive\n");
            return 1;
        }
    };

    // Parse skip, length, display_offset
    let skip_arg = match opts.skip {
        Some(s) => match parse_byte_offset(s, block_size) {
            Ok(v) => Some(v),
            Err(_) => {
                eprint_msg(b"Error: failed to parse --skip argument\n");
                return 1;
            }
        },
        None => None,
    };

    let limit = match opts.length {
        Some(s) => match parse_byte_offset(s, block_size)
            .ok()
            .and_then(|b| b.assume_forward_offset_from_start().ok())
        {
            Some(v) => Some(u64::from(v)),
            None => {
                eprint_msg(b"Error: failed to parse --length argument\n");
                return 1;
            }
        },
        None => None,
    };

    let display_offset = match parse_byte_offset(opts.display_offset, block_size)
        .ok()
        .and_then(|b| b.assume_forward_offset_from_start().ok())
    {
        Some(v) => u64::from(v),
        None => {
            eprint_msg(b"Error: failed to parse --display-offset argument\n");
            return 1;
        }
    };

    // Parse base
    let base = match opts.base {
        "2" | "b" | "bin" | "binary" => Base::Binary,
        "8" | "o" | "oct" | "octal" => Base::Octal,
        "10" | "d" | "dec" | "decimal" => Base::Decimal,
        "16" | "x" | "hex" | "hexadecimal" => Base::Hexadecimal,
        _ => {
            eprint_msg(b"Error: invalid base\n");
            return 1;
        }
    };
    let base_digits: u64 = match base {
        Base::Binary => 8,
        Base::Octal | Base::Decimal => 3,
        Base::Hexadecimal => 2,
    };

    let no_color_env = getenv_bytes(b"NO_COLOR\0").is_some();
    let color_when = opts.color.unwrap_or(if opts.plain {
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

    let border_style = opts.border.unwrap_or(if opts.plain {
        BorderStyle::None
    } else {
        BorderStyle::Unicode
    });
    let squeeze = !opts.no_squeezing;
    let show_char_panel = !opts.no_characters && !opts.plain;
    let show_position_panel = !opts.no_position && !opts.plain;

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

    let term_w = terminal_cols();
    let gs = opts.group_size as u64;
    let panels = if opts.panels == Some("auto") {
        max_panels_fn(term_w, base_digits, gs)
    } else if let Some(p_str) = opts.panels {
        match p_str.parse::<u64>() {
            Ok(v) if v > 0 => v,
            _ => {
                eprint_msg(b"Error: failed to parse --panels argument\n");
                return 1;
            }
        }
    } else if let Some(tw) = opts.terminal_width {
        max_panels_fn(tw, base_digits, gs)
    } else {
        let m = max_panels_fn(term_w, base_digits, gs);
        if m < 2 { m } else { 2 }
    };

    let endianness = if opts.little_endian_flag {
        Endianness::Little
    } else {
        opts.endianness.unwrap_or(Endianness::Big)
    };

    // Open input fd
    let mut opened_fd: Option<i32> = None;
    let fd = match opts.file {
        Some(path) if path != b"-" => {
            // Copy path to NUL-terminated stack buffer (or heap if > 4095)
            let mut path_buf = [0u8; 4096];
            if path.len() >= path_buf.len() {
                eprint_msg(b"Error: path too long\n");
                return 1;
            }
            path_buf[..path.len()].copy_from_slice(path);
            path_buf[path.len()] = 0;
            let f = unsafe { open(path_buf.as_ptr() as *const i8, O_RDONLY) };
            if f < 0 {
                eprint_msg(b"Error: failed to open file\n");
                return 1;
            }
            if let Some(st) = fstat_fd(f) {
                if is_dir(&st) {
                    unsafe { close(f) };
                    eprint_msg(b"Error: input is a directory.\n");
                    return 1;
                }
            }
            opened_fd = Some(f);
            f
        }
        _ => STDIN_FD,
    };

    let st = fstat_fd(fd);
    let is_regular_file = st.as_ref().map(|s| is_reg(s) && s.st_size >= 0).unwrap_or(false);
    let file_size = st.as_ref().map(|s| s.st_size.max(0) as u64).unwrap_or(0);

    // Handle --skip
    let skip_offset: u64 = if let Some(ByteOffset { kind, value }) = skip_arg {
        let val = value.into_inner();
        let seek_res = match kind {
            ByteOffsetKind::ForwardFromBeginning | ByteOffsetKind::ForwardFromLastOffset => {
                if fd == STDIN_FD {
                    skip_by_reading(fd, val as u64)
                } else {
                    let r = unsafe { lseek(fd, val, SEEK_CUR) };
                    if r < 0 {
                        if errno() == ESPIPE {
                            skip_by_reading(fd, val as u64)
                        } else {
                            Err(errno())
                        }
                    } else {
                        Ok(r as u64)
                    }
                }
            }
            ByteOffsetKind::BackwardFromEnd => {
                if fd == STDIN_FD {
                    Err(ESPIPE)
                } else {
                    let neg = match val.checked_neg() {
                        Some(v) => v,
                        None => {
                            if let Some(f) = opened_fd {
                                unsafe { close(f) };
                            }
                            eprint_msg(b"Error: Failed to jump to the desired input position.\n");
                            return 1;
                        }
                    };
                    let r = unsafe { lseek(fd, neg, SEEK_END) };
                    if r < 0 {
                        Err(errno())
                    } else {
                        Ok(r as u64)
                    }
                }
            }
        };
        match seek_res {
            Ok(off) => off,
            Err(_) => {
                if let Some(f) = opened_fd {
                    unsafe { close(f) };
                }
                eprint_msg(
                    b"Error: Failed to jump to the desired input position. \
                      This could be caused by a negative offset that is too large or by \
                      an input that is not seek-able (e.g. if the input comes from a pipe).\n",
                );
                return 1;
            }
        }
    } else {
        0
    };

    // Include mode
    if opts.include_mode {
        let var_name = opts.file.map(|p| {
            if p == b"-" {
                b"stdin" as &[u8]
            } else {
                // basename
                match p.iter().rposition(|&b| b == b'/') {
                    Some(idx) if idx + 1 < p.len() => &p[idx + 1..],
                    _ => p,
                }
            }
        });
        let res = run_include_fd(fd, limit, var_name);
        if let Some(f) = opened_fd {
            unsafe { close(f) };
        }
        return match res {
            Ok(()) | Err(EPIPE) => 0,
            Err(_) => {
                eprint_msg(b"Error: I/O error\n");
                1
            }
        };
    }

    let cfg = FormatConfig {
        show_color,
        show_char_panel,
        show_position_panel,
        border_style,
        use_squeeze: squeeze,
        panels,
        group_size: opts.group_size,
        base,
        endianness,
        character_table: opts.character_table,
        color_scheme: opts.color_scheme,
        palette,
    };

    let res = if is_regular_file && file_size > 0 && opened_fd.is_some() {
        run_mmap_file(
            fd,
            file_size,
            skip_offset,
            limit,
            skip_offset + display_offset,
            &cfg,
        )
    } else {
        run_streaming_fd(fd, limit, skip_offset + display_offset, &cfg)
    };

    if let Some(f) = opened_fd {
        unsafe { close(f) };
    }

    match res {
        Ok(()) | Err(EPIPE) => 0,
        Err(_) => {
            eprint_msg(b"Error: I/O error\n");
            1
        }
    }
}

#[cfg(all(not(test), target_os = "linux", not(debug_assertions)))]
#[no_mangle]
pub extern "C" fn main(argc: i32, argv: *const *const u8) -> i32 {
    let mut slices: [&[u8]; 128] = [b""; 128];
    let n = (argc.max(0) as usize).min(128);
    unsafe {
        for i in 0..n {
            let p = *argv.add(i);
            let mut len = 0usize;
            while *p.add(len) != 0 {
                len += 1;
            }
            slices[i] = core::slice::from_raw_parts(p, len);
        }
    }
    run_with_args(&slices[..n])
}

#[cfg(not(all(not(test), target_os = "linux", not(debug_assertions))))]
fn main() {
    use std::os::unix::ffi::OsStrExt;
    let os_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let slices: Vec<&[u8]> = os_args.iter().map(|s| s.as_bytes()).collect();
    let code = run_with_args(&slices);
    if code != 0 {
        std::process::exit(code);
    }
}
