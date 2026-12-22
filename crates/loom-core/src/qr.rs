use anyhow::{Context, Result};
use qrcode::{Color, EcLevel, QrCode};

/// A QR code as rows of dark (`true`) and light modules, without the quiet
/// zone, for drawing in the desktop window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn encode(data: &str) -> Result<Self> {
        let code = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::M)
            .context("encode QR code")?;
        Ok(Self {
            width: code.width(),
            modules: code.to_colors().into_iter().map(|c| c == Color::Dark).collect(),
        })
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.width + x]
    }

    /// Two rows per line with half blocks, with a quiet zone, for terminals.
    /// Light modules are drawn as blocks so it scans on dark backgrounds.
    pub fn to_terminal_string(&self) -> String {
        const QUIET: usize = 2;
        let size = self.width + QUIET * 2;
        let light = |x: usize, y: usize| -> bool {
            if x < QUIET || y < QUIET || x >= self.width + QUIET || y >= self.width + QUIET {
                return true;
            }
            !self.is_dark(x - QUIET, y - QUIET)
        };
        let mut out = String::new();
        for y in (0..size).step_by(2) {
            for x in 0..size {
                let top = light(x, y);
                let bottom = y + 1 < size && light(x, y + 1);
                out.push(match (top, bottom) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                });
            }
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_a_pairing_uri() {
        let qr = QrMatrix::encode("loom://pair?h=100.64.0.1&p=7520&fp=ab&c=ABCD2345&n=box").unwrap();
        assert!(qr.width >= 21);
        assert_eq!(qr.modules.len(), qr.width * qr.width);
        // Finder pattern corners are dark.
        assert!(qr.is_dark(0, 0));
        assert!(qr.is_dark(qr.width - 1, 0));
        let s = qr.to_terminal_string();
        assert_eq!(s.lines().count(), (qr.width + 4).div_ceil(2));
    }
}
