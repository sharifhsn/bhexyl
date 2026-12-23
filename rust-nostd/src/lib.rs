pub mod colors;
pub mod engine;
pub mod input;

pub use colors::*;
pub use engine::{Base, BorderStyle, CharacterTable, ColorScheme, Endianness};
pub use input::*;

use std::io::{self, Read, Write};
use std::sync::LazyLock;

use crate::engine::{
    format_border, format_empty, format_full_lines, format_general_line, has_avx2, FormatConfig,
    PackedColorTables, Squeezer,
};

pub static COLOR_NULL: LazyLock<String> = LazyLock::new(|| init_env_color("NULL", DEFAULT_COLOR_NULL));
pub static COLOR_OFFSET: LazyLock<String> =
    LazyLock::new(|| init_env_color("OFFSET", DEFAULT_COLOR_OFFSET));
pub static COLOR_ASCII_PRINTABLE: LazyLock<String> =
    LazyLock::new(|| init_env_color("ASCII_PRINTABLE", DEFAULT_COLOR_ASCII_PRINTABLE));
pub static COLOR_ASCII_WHITESPACE: LazyLock<String> =
    LazyLock::new(|| init_env_color("ASCII_WHITESPACE", DEFAULT_COLOR_ASCII_WHITESPACE));
pub static COLOR_ASCII_OTHER: LazyLock<String> =
    LazyLock::new(|| init_env_color("ASCII_OTHER", DEFAULT_COLOR_ASCII_OTHER));
pub static COLOR_NONASCII: LazyLock<String> =
    LazyLock::new(|| init_env_color("NONASCII", DEFAULT_COLOR_NONASCII));

fn init_env_color(name: &str, default: &[u8]) -> String {
    let key = format!("HEXYL_COLOR_{name}");
    if let Ok(val) = std::env::var(key) {
        if let Some(seq) = parse_color_seq(val.as_bytes()) {
            return String::from_utf8_lossy(seq.as_slice()).into_owned();
        }
    }
    String::from_utf8_lossy(default).into_owned()
}

fn palette_from_env() -> ColorPalette {
    let get = |key: &str, default: &[u8]| -> ColorSeq {
        if let Ok(val) = std::env::var(key) {
            if let Some(seq) = parse_color_seq(val.as_bytes()) {
                return seq;
            }
        }
        ColorSeq::from_slice(default)
    };
    ColorPalette::from_seqs(
        get("HEXYL_COLOR_OFFSET", DEFAULT_COLOR_OFFSET),
        get("HEXYL_COLOR_NULL", DEFAULT_COLOR_NULL),
        get("HEXYL_COLOR_ASCII_PRINTABLE", DEFAULT_COLOR_ASCII_PRINTABLE),
        get("HEXYL_COLOR_ASCII_WHITESPACE", DEFAULT_COLOR_ASCII_WHITESPACE),
        get("HEXYL_COLOR_ASCII_OTHER", DEFAULT_COLOR_ASCII_OTHER),
        get("HEXYL_COLOR_NONASCII", DEFAULT_COLOR_NONASCII),
    )
}

#[derive(Copy, Clone)]
pub enum ByteCategory {
    Null,
    AsciiPrintable,
    AsciiWhitespace,
    AsciiOther,
    NonAscii,
}

pub enum IncludeMode {
    File(String),
    Stdin,
    Slice,
    Off,
}

pub struct PrinterBuilder<'a, Writer: Write> {
    writer: &'a mut Writer,
    show_color: bool,
    show_char_panel: bool,
    show_position_panel: bool,
    border_style: BorderStyle,
    use_squeeze: bool,
    panels: u64,
    group_size: u8,
    base: Base,
    endianness: Endianness,
    character_table: CharacterTable,
    include_mode: IncludeMode,
    color_scheme: ColorScheme,
}

impl<'a, Writer: Write> PrinterBuilder<'a, Writer> {
    pub fn new(writer: &'a mut Writer) -> Self {
        PrinterBuilder {
            writer,
            show_color: true,
            show_char_panel: true,
            show_position_panel: true,
            border_style: BorderStyle::Unicode,
            use_squeeze: true,
            panels: 2,
            group_size: 1,
            base: Base::Hexadecimal,
            endianness: Endianness::Big,
            character_table: CharacterTable::Default,
            include_mode: IncludeMode::Off,
            color_scheme: ColorScheme::Default,
        }
    }

    pub fn show_color(mut self, show_color: bool) -> Self {
        self.show_color = show_color;
        self
    }

    pub fn show_char_panel(mut self, show_char_panel: bool) -> Self {
        self.show_char_panel = show_char_panel;
        self
    }

    pub fn show_position_panel(mut self, show_position_panel: bool) -> Self {
        self.show_position_panel = show_position_panel;
        self
    }

    pub fn with_border_style(mut self, border_style: BorderStyle) -> Self {
        self.border_style = border_style;
        self
    }

    pub fn enable_squeezing(mut self, enable: bool) -> Self {
        self.use_squeeze = enable;
        self
    }

    pub fn num_panels(mut self, num: u64) -> Self {
        self.panels = num;
        self
    }

    pub fn group_size(mut self, num: u8) -> Self {
        self.group_size = num;
        self
    }

    pub fn with_base(mut self, base: Base) -> Self {
        self.base = base;
        self
    }

    pub fn endianness(mut self, endianness: Endianness) -> Self {
        self.endianness = endianness;
        self
    }

    pub fn character_table(mut self, character_table: CharacterTable) -> Self {
        self.character_table = character_table;
        self
    }

    pub fn include_mode(mut self, include: IncludeMode) -> Self {
        self.include_mode = include;
        self
    }

    pub fn color_scheme(mut self, color_scheme: ColorScheme) -> Self {
        self.color_scheme = color_scheme;
        self
    }

    pub fn build(self) -> Printer<'a, Writer> {
        let palette = palette_from_env();
        Printer {
            writer: self.writer,
            display_offset: 0,
            include_mode: self.include_mode,
            cfg: FormatConfig {
                show_color: self.show_color,
                show_char_panel: self.show_char_panel,
                show_position_panel: self.show_position_panel,
                border_style: self.border_style,
                use_squeeze: self.use_squeeze,
                panels: self.panels,
                group_size: self.group_size,
                base: self.base,
                endianness: self.endianness,
                character_table: self.character_table,
                color_scheme: self.color_scheme,
                palette,
            },
        }
    }
}

pub struct Printer<'a, Writer: Write> {
    writer: &'a mut Writer,
    display_offset: u64,
    include_mode: IncludeMode,
    cfg: FormatConfig,
}

impl<'a, Writer: Write> Printer<'a, Writer> {
    pub fn display_offset(&mut self, display_offset: u64) -> &mut Self {
        self.display_offset = display_offset;
        self
    }

    pub fn print_all<Reader: Read>(&mut self, mut reader: Reader) -> io::Result<()> {
        match &self.include_mode {
            IncludeMode::File(filename) => {
                let var_name: String = filename
                    .chars()
                    .map(|c| if c.is_alphanumeric() { c } else { '_' })
                    .collect();
                writeln!(self.writer, "unsigned char {}[] = {{", var_name)?;
                let total = self.print_include(&mut reader)?;
                writeln!(self.writer, "}};")?;
                writeln!(self.writer, "unsigned int {}_len = {};", var_name, total)?;
                self.writer.flush()?;
                return Ok(());
            }
            IncludeMode::Stdin | IncludeMode::Slice => {
                self.print_include(&mut reader)?;
                self.writer.flush()?;
                return Ok(());
            }
            IncludeMode::Off => {}
        }

        let use_avx2 = has_avx2();
        let tables = PackedColorTables::build(&self.cfg);
        let line_len = self.cfg.line_bytes();
        let max_line = self.cfg.max_bytes_per_line();
        let in_cap = ((64 * 1024usize / line_len).max(1)) * line_len;
        let out_cap = ((in_cap / line_len) * max_line + 128).max(max_line * 3 + 1024);

        let mut in_buf = vec![0u8; in_cap];
        let mut out_buf = vec![0u8; out_cap];
        let mut buffered = 0usize;
        let mut is_empty = true;
        let mut idx = 0u64;
        let mut sq = if self.cfg.use_squeeze {
            Squeezer::Ignore
        } else {
            Squeezer::Disabled
        };
        let mut sq_byte = 0u8;

        loop {
            let n = reader.read(&mut in_buf[buffered..])?;
            buffered += n;

            if n == 0 {
                if is_empty {
                    let wn = format_empty(&self.cfg, &mut out_buf);
                    self.writer.write_all(&out_buf[..wn])?;
                    self.writer.flush()?;
                    return Ok(());
                }
                let mut wn = 0usize;
                if buffered > 0 {
                    wn += unsafe {
                        format_general_line(
                            &in_buf[..buffered],
                            self.display_offset + idx,
                            &self.cfg,
                            false,
                            &mut out_buf[wn..],
                        )
                    };
                } else if sq == Squeezer::Delete {
                    wn += unsafe {
                        format_general_line(
                            &[],
                            self.display_offset + idx,
                            &self.cfg,
                            false,
                            &mut out_buf[wn..],
                        )
                    };
                }
                wn += format_border(&self.cfg, false, &mut out_buf[wn..]);
                if wn > 0 {
                    self.writer.write_all(&out_buf[..wn])?;
                }
                self.writer.flush()?;
                return Ok(());
            }

            if is_empty {
                let hn = format_border(&self.cfg, true, &mut out_buf);
                if hn > 0 {
                    self.writer.write_all(&out_buf[..hn])?;
                }
                is_empty = false;
            }

            let full = (buffered / line_len) * line_len;
            if full > 0 {
                let (wn, nsq, nsqb) = format_full_lines(
                    &in_buf[..full],
                    self.display_offset + idx,
                    &self.cfg,
                    &tables,
                    sq,
                    sq_byte,
                    &mut out_buf,
                    use_avx2,
                );
                sq = nsq;
                sq_byte = nsqb;
                idx += full as u64;
                if wn > 0 {
                    self.writer.write_all(&out_buf[..wn])?;
                }
                let left = buffered - full;
                if left > 0 {
                    in_buf.copy_within(full..buffered, 0);
                }
                buffered = left;
            }
        }
    }

    fn print_include<Reader: Read>(&mut self, reader: &mut Reader) -> io::Result<usize> {
        let mut buffer = [0u8; 8192];
        let mut total_bytes = 0usize;
        let mut is_first_chunk = true;
        let mut line_counter = 0usize;
        loop {
            let bytes_read = reader.read(&mut buffer)?;
            if bytes_read == 0 {
                break;
            }
            total_bytes += bytes_read;
            for &byte in &buffer[..bytes_read] {
                if line_counter % 12 == 0 {
                    if !is_first_chunk || line_counter > 0 {
                        writeln!(self.writer, ",")?;
                    }
                    write!(self.writer, "  ")?;
                    is_first_chunk = false;
                } else {
                    write!(self.writer, ", ")?;
                }
                write!(self.writer, "0x{:02x}", byte)?;
                line_counter += 1;
            }
        }
        writeln!(self.writer)?;
        Ok(total_bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::str;

    use super::*;

    fn assert_print_all_output<Reader: Read>(input: Reader, expected_string: String) {
        let mut output = vec![];
        let mut printer = PrinterBuilder::new(&mut output)
            .show_color(false)
            .show_char_panel(true)
            .show_position_panel(true)
            .with_border_style(BorderStyle::Unicode)
            .enable_squeezing(true)
            .num_panels(2)
            .group_size(1)
            .with_base(Base::Hexadecimal)
            .endianness(Endianness::Big)
            .character_table(CharacterTable::Default)
            .include_mode(IncludeMode::Off)
            .color_scheme(ColorScheme::Default)
            .build();

        printer.print_all(input).unwrap();

        let actual_string: &str = str::from_utf8(&output).unwrap();
        assert_eq!(actual_string, expected_string,)
    }

    #[test]
    fn empty_file_passes() {
        let input = io::empty();
        let expected_string = "\
┌────────┬─────────────────────────┬─────────────────────────┬────────┬────────┐
│        │ No content              │                         │        │        │
└────────┴─────────────────────────┴─────────────────────────┴────────┴────────┘
"
        .to_owned();
        assert_print_all_output(input, expected_string);
    }

    #[test]
    fn short_input_passes() {
        let input = io::Cursor::new(b"spam");
        let expected_string = "\
┌────────┬─────────────────────────┬─────────────────────────┬────────┬────────┐
│00000000│ 73 70 61 6d             ┊                         │spam    ┊        │
└────────┴─────────────────────────┴─────────────────────────┴────────┴────────┘
"
        .to_owned();
        assert_print_all_output(input, expected_string);
    }

    #[test]
    fn display_offset() {
        let input = io::Cursor::new(b"spamspamspamspamspam");
        let expected_string = "\
┌────────┬─────────────────────────┬─────────────────────────┬────────┬────────┐
│deadbeef│ 73 70 61 6d 73 70 61 6d ┊ 73 70 61 6d 73 70 61 6d │spamspam┊spamspam│
│deadbeff│ 73 70 61 6d             ┊                         │spam    ┊        │
└────────┴─────────────────────────┴─────────────────────────┴────────┴────────┘
"
        .to_owned();

        let mut output = vec![];
        let mut printer: Printer<Vec<u8>> = PrinterBuilder::new(&mut output)
            .show_color(false)
            .show_char_panel(true)
            .show_position_panel(true)
            .with_border_style(BorderStyle::Unicode)
            .enable_squeezing(true)
            .num_panels(2)
            .group_size(1)
            .with_base(Base::Hexadecimal)
            .endianness(Endianness::Big)
            .character_table(CharacterTable::Default)
            .include_mode(IncludeMode::Off)
            .color_scheme(ColorScheme::Default)
            .build();
        printer.display_offset(0xdeadbeef);

        printer.print_all(input).unwrap();

        let actual_string: &str = str::from_utf8(&output).unwrap();
        assert_eq!(actual_string, expected_string)
    }

    #[test]
    fn multiple_panels() {
        let input = io::Cursor::new(b"supercalifragilisticexpialidocioussupercalifragilisticexpialidocioussupercalifragilisticexpialidocious");
        let expected_string = "\
┌────────┬─────────────────────────┬─────────────────────────┬─────────────────────────┬─────────────────────────┬────────┬────────┬────────┬────────┐
│00000000│ 73 75 70 65 72 63 61 6c ┊ 69 66 72 61 67 69 6c 69 ┊ 73 74 69 63 65 78 70 69 ┊ 61 6c 69 64 6f 63 69 6f │supercal┊ifragili┊sticexpi┊alidocio│
│00000020│ 75 73 73 75 70 65 72 63 ┊ 61 6c 69 66 72 61 67 69 ┊ 6c 69 73 74 69 63 65 78 ┊ 70 69 61 6c 69 64 6f 63 │ussuperc┊alifragi┊listicex┊pialidoc│
│00000040│ 69 6f 75 73 73 75 70 65 ┊ 72 63 61 6c 69 66 72 61 ┊ 67 69 6c 69 73 74 69 63 ┊ 65 78 70 69 61 6c 69 64 │ioussupe┊rcalifra┊gilistic┊expialid│
│00000060│ 6f 63 69 6f 75 73       ┊                         ┊                         ┊                         │ocious  ┊        ┊        ┊        │
└────────┴─────────────────────────┴─────────────────────────┴─────────────────────────┴─────────────────────────┴────────┴────────┴────────┴────────┘
"
        .to_owned();

        let mut output = vec![];
        let mut printer: Printer<Vec<u8>> = PrinterBuilder::new(&mut output)
            .show_color(false)
            .show_char_panel(true)
            .show_position_panel(true)
            .with_border_style(BorderStyle::Unicode)
            .enable_squeezing(true)
            .num_panels(4)
            .group_size(1)
            .with_base(Base::Hexadecimal)
            .endianness(Endianness::Big)
            .character_table(CharacterTable::Default)
            .include_mode(IncludeMode::Off)
            .color_scheme(ColorScheme::Default)
            .build();

        printer.print_all(input).unwrap();

        let actual_string: &str = str::from_utf8(&output).unwrap();
        assert_eq!(actual_string, expected_string)
    }

    #[test]
    fn squeeze_works() {
        let input = io::Cursor::new(b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        let expected_string = "\
┌────────┬─────────────────────────┬─────────────────────────┬────────┬────────┐
│00000000│ 00 00 00 00 00 00 00 00 ┊ 00 00 00 00 00 00 00 00 │⋄⋄⋄⋄⋄⋄⋄⋄┊⋄⋄⋄⋄⋄⋄⋄⋄│
│*       │                         ┊                         │        ┊        │
│00000020│ 00                      ┊                         │⋄       ┊        │
└────────┴─────────────────────────┴─────────────────────────┴────────┴────────┘
"
        .to_owned();
        assert_print_all_output(input, expected_string);
    }

    #[test]
    fn squeeze_nonzero() {
        let input = io::Cursor::new(b"000000000000000000000000000000000");
        let expected_string = "\
┌────────┬─────────────────────────┬─────────────────────────┬────────┬────────┐
│00000000│ 30 30 30 30 30 30 30 30 ┊ 30 30 30 30 30 30 30 30 │00000000┊00000000│
│*       │                         ┊                         │        ┊        │
│00000020│ 30                      ┊                         │0       ┊        │
└────────┴─────────────────────────┴─────────────────────────┴────────┴────────┘
"
        .to_owned();
        assert_print_all_output(input, expected_string);
    }

    #[test]
    fn squeeze_multiple_panels() {
        let input = io::Cursor::new(b"0000000000000000000000000000000000000000000000000");
        let expected_string = "\
┌────────┬─────────────────────────┬─────────────────────────┬─────────────────────────┬────────┬────────┬────────┐
│00000000│ 30 30 30 30 30 30 30 30 ┊ 30 30 30 30 30 30 30 30 ┊ 30 30 30 30 30 30 30 30 │00000000┊00000000┊00000000│
│*       │                         ┊                         ┊                         │        ┊        ┊        │
│00000030│ 30                      ┊                         ┊                         │0       ┊        ┊        │
└────────┴─────────────────────────┴─────────────────────────┴─────────────────────────┴────────┴────────┴────────┘
"
        .to_owned();

        let mut output = vec![];
        let mut printer: Printer<Vec<u8>> = PrinterBuilder::new(&mut output)
            .show_color(false)
            .show_char_panel(true)
            .show_position_panel(true)
            .with_border_style(BorderStyle::Unicode)
            .enable_squeezing(true)
            .num_panels(3)
            .group_size(1)
            .with_base(Base::Hexadecimal)
            .endianness(Endianness::Big)
            .character_table(CharacterTable::Default)
            .include_mode(IncludeMode::Off)
            .color_scheme(ColorScheme::Default)
            .build();

        printer.print_all(input).unwrap();

        let actual_string: &str = str::from_utf8(&output).unwrap();
        assert_eq!(actual_string, expected_string)
    }

    #[test]
    fn display_offset_in_last_line() {
        let input = io::Cursor::new(b"AAAAAAAAAAAAAAAACCCC");
        let expected_string = "\
┌────────┬─────────────────────────┬─────────────────────────┬────────┬────────┐
│00000000│ 41 41 41 41 41 41 41 41 ┊ 41 41 41 41 41 41 41 41 │AAAAAAAA┊AAAAAAAA│
│00000010│ 43 43 43 43             ┊                         │CCCC    ┊        │
└────────┴─────────────────────────┴─────────────────────────┴────────┴────────┘
"
        .to_owned();
        assert_print_all_output(input, expected_string);
    }

    #[test]
    fn include_mode_from_file() {
        let input = io::Cursor::new(b"spamspamspamspamspam");
        let expected_string = "unsigned char test_txt[] = {
  0x73, 0x70, 0x61, 0x6d, 0x73, 0x70, 0x61, 0x6d, 0x73, 0x70, 0x61, 0x6d,
  0x73, 0x70, 0x61, 0x6d, 0x73, 0x70, 0x61, 0x6d
};
unsigned int test_txt_len = 20;
"
        .to_owned();
        let mut output = vec![];
        let mut printer: Printer<Vec<u8>> = PrinterBuilder::new(&mut output)
            .show_color(false)
            .show_char_panel(true)
            .show_position_panel(true)
            .with_border_style(BorderStyle::Unicode)
            .enable_squeezing(true)
            .num_panels(2)
            .group_size(1)
            .with_base(Base::Hexadecimal)
            .endianness(Endianness::Big)
            .character_table(CharacterTable::Default)
            .include_mode(IncludeMode::File("test.txt".to_owned()))
            .color_scheme(ColorScheme::Default)
            .build();

        printer.print_all(input).unwrap();

        let actual_string: &str = str::from_utf8(&output).unwrap();
        assert_eq!(actual_string, expected_string)
    }

    #[test]
    fn include_mode_from_stdin() {
        let input = io::Cursor::new(b"spamspamspamspamspam");
        let expected_string =
            "  0x73, 0x70, 0x61, 0x6d, 0x73, 0x70, 0x61, 0x6d, 0x73, 0x70, 0x61, 0x6d,
  0x73, 0x70, 0x61, 0x6d, 0x73, 0x70, 0x61, 0x6d
"
            .to_owned();
        let mut output = vec![];
        let mut printer: Printer<Vec<u8>> = PrinterBuilder::new(&mut output)
            .show_color(false)
            .show_char_panel(true)
            .show_position_panel(true)
            .with_border_style(BorderStyle::Unicode)
            .enable_squeezing(true)
            .num_panels(2)
            .group_size(1)
            .with_base(Base::Hexadecimal)
            .endianness(Endianness::Big)
            .character_table(CharacterTable::Default)
            .include_mode(IncludeMode::Stdin)
            .color_scheme(ColorScheme::Default)
            .build();

        printer.print_all(input).unwrap();

        let actual_string: &str = str::from_utf8(&output).unwrap();
        assert_eq!(actual_string, expected_string)
    }
}
