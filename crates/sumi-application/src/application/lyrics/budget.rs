//! Shared allocation limits for every lyric format and provider merge.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub input: usize,
    pub lines: usize,
    pub text: usize,
    pub words: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            input: super::MAX_LYRIC_INPUT_BYTES,
            lines: 20_000,
            text: 8 * 1024 * 1024,
            words: 100_000,
        }
    }
}

pub(super) struct Budget {
    remaining: Limits,
}
impl Default for Budget {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}
impl Budget {
    pub fn new(limits: Limits) -> Self {
        Self { remaining: limits }
    }
    pub fn input(&mut self, bytes: usize) -> Result<(), String> {
        take(&mut self.remaining.input, bytes, "input bytes")
    }
    pub fn lines(&mut self, count: usize) -> Result<(), String> {
        take(&mut self.remaining.lines, count, "output lines")
    }
    pub fn text(&mut self, bytes: usize) -> Result<(), String> {
        take(&mut self.remaining.text, bytes, "cumulative text bytes")
    }
    pub fn word(&mut self, bytes: usize) -> Result<(), String> {
        take(&mut self.remaining.words, 1, "words")?;
        self.text(bytes)
    }
}
fn take(remaining: &mut usize, amount: usize, resource: &str) -> Result<(), String> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or_else(|| format!("Lyric parser exceeds its {resource} limit"))?;
    Ok(())
}
