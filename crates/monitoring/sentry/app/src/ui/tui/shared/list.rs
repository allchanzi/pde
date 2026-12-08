use std::cell::Cell;
use std::ops::Range;

use tuikit::Nav;

/// Cursor of a scrolled list. Rendering writes the viewport so paging knows its size.
#[derive(Debug, Default)]
pub struct Cursor {
    pub index: usize,
    offset: Cell<usize>,
    page: Cell<usize>,
}

impl Cursor {
    pub fn nav(&mut self, nav: Nav, len: usize) {
        self.index = nav.apply(self.index, len, self.page.get().max(1));
    }

    pub fn clamp(&mut self, len: usize) {
        self.index = self.index.min(len.saturating_sub(1));
    }

    /// Scrolls so the cursor row is the first one shown.
    pub fn to_top(&self) {
        self.offset.set(self.index);
    }

    pub fn reset(&mut self) {
        self.index = 0;
        self.offset.set(0);
    }

    /// Rows to draw in a viewport `height` rows high, keeping the cursor visible.
    pub fn window(&self, len: usize, height: usize) -> Range<usize> {
        self.page.set(height);
        let mut offset = self.offset.get().min(len.saturating_sub(height));
        if self.index < offset {
            offset = self.index;
        } else if height > 0 && self.index >= offset + height {
            offset = self.index + 1 - height;
        }
        self.offset.set(offset);
        offset..(offset + height).min(len)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn window_follows_cursor() {
        let mut cursor = super::Cursor {
            index: 7,
            ..Default::default()
        };
        assert_eq!(cursor.window(10, 3), 5..8);
        cursor.index = 6;
        assert_eq!(cursor.window(10, 3), 5..8);
        cursor.index = 0;
        assert_eq!(cursor.window(10, 3), 0..3);
    }
}
