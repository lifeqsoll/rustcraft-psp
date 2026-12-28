use core::fmt::{self, Write};

const HUD_LINE_BYTES: usize = 56;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HudTextError {
    TooManyLines,
    LineTooLong,
}

pub(crate) struct HudText {
    lines: [[u8; HUD_LINE_BYTES]; 11],
    lengths: [u8; 11],
    count: usize,
}

impl HudText {
    pub(crate) fn new() -> Self {
        Self {
            lines: [[b' '; HUD_LINE_BYTES]; 11],
            lengths: [0; 11],
            count: 0,
        }
    }

    pub(crate) fn push(&mut self, arguments: fmt::Arguments<'_>) -> Result<(), HudTextError> {
        let line = self
            .lines
            .get_mut(self.count)
            .ok_or(HudTextError::TooManyLines)?;
        let mut writer = FixedWriter {
            bytes: line,
            len: 0,
        };
        writer
            .write_fmt(arguments)
            .map_err(|_| HudTextError::LineTooLong)?;
        self.lengths[self.count] = writer.len as u8;
        self.count += 1;
        Ok(())
    }

    pub(crate) fn line_count(&self) -> usize {
        self.count
    }

    pub(crate) fn line(&self, index: usize) -> &[u8] {
        let length = usize::from(self.lengths[index]);
        &self.lines[index][..length]
    }
}

struct FixedWriter<'a> {
    bytes: &'a mut [u8],
    len: usize,
}

impl fmt::Write for FixedWriter<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.len.checked_add(value.len()).ok_or(fmt::Error)?;
        if end > self.bytes.len() || !value.is_ascii() {
            return Err(fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(value.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{HudText, HudTextError, HUD_LINE_BYTES};

    #[test]
    fn bucket_carry_header_fits_a_hud_line() {
        let mut hud = HudText::new();
        hud.push(format_args!(
            "CREATIVE INV TAB All PAGE 5/9 CARRY WATER BUCKET X1"
        ))
        .expect("water bucket carry header should fit");

        assert_eq!(hud.line_count(), 1);
        assert_eq!(
            hud.line(0),
            b"CREATIVE INV TAB All PAGE 5/9 CARRY WATER BUCKET X1"
        );
    }

    #[test]
    fn oversized_line_reports_capacity_error() {
        let mut hud = HudText::new();
        let error = hud.push(format_args!("{}", "X".repeat(HUD_LINE_BYTES + 1)));

        assert_eq!(error, Err(HudTextError::LineTooLong));
    }
}
