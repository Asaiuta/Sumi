//! Shared allocation limits for every lyric format and provider merge.
#[derive(Debug)]
pub(super) struct BudgetExceeded(pub &'static str);

impl From<BudgetExceeded> for String {
    fn from(error: BudgetExceeded) -> Self {
        format!("Lyric parser exceeds its {} limit", error.0)
    }
}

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
            lines: super::MAX_LYRIC_LINES,
            text: 8 * 1024 * 1024,
            words: super::MAX_LYRIC_WORDS,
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
    pub fn input(&mut self, bytes: usize) -> Result<(), BudgetExceeded> {
        take(&mut self.remaining.input, bytes, "input bytes")
    }
    pub fn lines(&mut self, count: usize) -> Result<(), BudgetExceeded> {
        take(&mut self.remaining.lines, count, "output lines")
    }
    pub fn text(&mut self, bytes: usize) -> Result<(), BudgetExceeded> {
        take(&mut self.remaining.text, bytes, "cumulative text bytes")
    }
    pub fn word(&mut self, bytes: usize) -> Result<(), BudgetExceeded> {
        take(&mut self.remaining.words, 1, "words")?;
        self.text(bytes)
    }
}
fn take(
    remaining: &mut usize,
    amount: usize,
    resource: &'static str,
) -> Result<(), BudgetExceeded> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or(BudgetExceeded(resource))?;
    Ok(())
}
