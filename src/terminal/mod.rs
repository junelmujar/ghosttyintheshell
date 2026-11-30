#[cfg(has_libghostty_vt)]
pub mod ffi;
pub mod pty;
pub mod worker;

use std::marker::PhantomData;

/// Compile-time indicator of whether `libghostty-vt` was discovered and linked by `build.rs`.
pub const HAS_LIBGHOSTTY_VT: bool = cfg!(has_libghostty_vt);

/// Returns the linked `libghostty-vt` version string (e.g. `"1.0.1"`), if linked.
pub fn libghostty_version() -> Option<&'static str> {
    #[cfg(has_libghostty_vt)]
    {
        // SAFETY: `ghostty_version()` returns a static, non-NULL, NUL-terminated C string
        // valid for the entire lifetime of the process per `<ghostty/vt/build_info.h>`.
        let ptr = unsafe { ffi::ghostty_version() };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: `ptr` is non-NULL and points to a valid static NUL-terminated string.
        unsafe { std::ffi::CStr::from_ptr(ptr) }.to_str().ok()
    }
    #[cfg(not(has_libghostty_vt))]
    {
        None
    }
}

/// Returns whether the linked `libghostty-vt` build has SIMD acceleration enabled.
pub fn libghostty_has_simd() -> bool {
    #[cfg(has_libghostty_vt)]
    {
        let mut simd = false;
        // SAFETY: `GHOSTTY_BUILD_INFO_SIMD` expects a `bool *` output pointer.
        let rc = unsafe {
            ffi::ghostty_build_info(
                ffi::GHOSTTY_BUILD_INFO_SIMD,
                (&mut simd as *mut bool).cast(),
            )
        };
        rc == ffi::GHOSTTY_SUCCESS && simd
    }
    #[cfg(not(has_libghostty_vt))]
    {
        false
    }
}

/// Checks whether a paste payload is safe (no embedded newlines/CR or bracketed-paste breakout).
pub fn is_paste_safe(text: &str) -> bool {
    #[cfg(has_libghostty_vt)]
    {
        // SAFETY: `text.as_ptr()` is valid for `text.len()` bytes.
        unsafe { ffi::ghostty_paste_is_safe(text.as_ptr().cast(), text.len()) }
    }
    #[cfg(not(has_libghostty_vt))]
    {
        !text.contains('\n') && !text.contains('\r') && !text.contains("\x1b[201~")
    }
}

/// Encodes paste text safely using `libghostty-vt` (stripping unsafe control chars and
/// optionally wrapping in bracketed paste sequences).
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    #[cfg(has_libghostty_vt)]
    {
        let mut scratch = text.as_bytes().to_vec();
        let mut needed: usize = 0;
        // SAFETY: Querying required size with NULL output buffer and valid mutable `scratch`.
        let rc = unsafe {
            ffi::ghostty_paste_encode(
                scratch.as_mut_ptr().cast(),
                scratch.len(),
                bracketed,
                std::ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        if rc == ffi::GHOSTTY_SUCCESS && needed == 0 {
            return Vec::new();
        }
        if rc != ffi::GHOSTTY_OUT_OF_SPACE || needed == 0 {
            return text.as_bytes().to_vec();
        }
        let mut out = vec![0u8; needed];
        let mut written: usize = 0;
        // SAFETY: `out` has capacity `needed` bytes and `scratch` is valid for `scratch.len()`.
        let enc_rc = unsafe {
            ffi::ghostty_paste_encode(
                scratch.as_mut_ptr().cast(),
                scratch.len(),
                bracketed,
                out.as_mut_ptr(),
                out.len(),
                &mut written,
            )
        };
        if enc_rc == ffi::GHOSTTY_SUCCESS {
            out.truncate(written);
            out
        } else {
            text.as_bytes().to_vec()
        }
    }
    #[cfg(not(has_libghostty_vt))]
    {
        if bracketed {
            let mut out = Vec::with_capacity(text.len() + 12);
            out.extend_from_slice(b"\x1b[200~");
            out.extend_from_slice(text.as_bytes());
            out.extend_from_slice(b"\x1b[201~");
            out
        } else {
            text.replace('\n', "\r").into_bytes()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellStyle {
    pub fg: Option<RgbColor>,
    pub bg: Option<RgbColor>,
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub underline: bool,
    pub inverse: bool,
}

/// A contiguous run of cells on a single row sharing the exact same visual style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledRun {
    pub text: String,
    pub style: CellStyle,
}

/// Compact, thread-safe snapshot of a visible terminal viewport emitted by a VT worker thread
/// to the GPUI UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSnapshot {
    pub cols: u16,
    pub rows: u16,
    pub cursor_col: u16,
    pub cursor_row: u16,
    pub cursor_visible: bool,
    pub bracketed_paste: bool,
    pub scrollbar_total: u64,
    pub scrollbar_offset: u64,
    pub scrollbar_len: u64,
    pub lines: Vec<String>,
    pub styled_rows: Vec<Vec<StyledRun>>,
}

impl TerminalSnapshot {
    pub fn empty(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: true,
            bracketed_paste: false,
            scrollbar_total: rows as u64,
            scrollbar_offset: 0,
            scrollbar_len: rows as u64,
            lines: Vec::new(),
            styled_rows: Vec::new(),
        }
    }

    /// True when terminal scrollback + active rows exceed the visible viewport height.
    pub fn has_scroll_overflow(&self) -> bool {
        self.scrollbar_total > self.scrollbar_len && self.scrollbar_len > 0
    }
}

/// Thread-local virtual terminal engine boundary backed by `libghostty-vt`.
///
/// Enforces `!Send` and `!Sync` via `PhantomData<*mut ()>` to match the `libghostty-vt` C API
/// contract (each terminal must live on its dedicated PTY/VT OS thread).
pub struct VtSurface {
    #[cfg(has_libghostty_vt)]
    handle: ffi::GhosttyTerminal,
    #[cfg(has_libghostty_vt)]
    render_state: ffi::GhosttyRenderState,
    #[cfg(has_libghostty_vt)]
    row_iter: ffi::GhosttyRenderStateRowIterator,
    #[cfg(has_libghostty_vt)]
    row_cells: ffi::GhosttyRenderStateRowCells,
    #[cfg(not(has_libghostty_vt))]
    buffer: Vec<String>,
    cols: u16,
    rows: u16,
    scrollback_limit: usize,
    _not_send_or_sync: PhantomData<*mut ()>,
}

impl VtSurface {
    pub fn new(cols: u16, rows: u16, scrollback_limit: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);

        #[cfg(has_libghostty_vt)]
        {
            let mut handle: ffi::GhosttyTerminal = std::ptr::null_mut();
            // SAFETY: Passing NULL allocator selects the default allocator; `cols` and `rows` are >= 1.
            let rc =
                unsafe { ffi::ghostty_terminal_new(std::ptr::null(), &mut handle, cols, rows) };
            assert!(
                rc == ffi::GHOSTTY_SUCCESS && !handle.is_null(),
                "ghostty_terminal_new failed with code {rc}"
            );

            // Configure physical scrollback line cap so memory stays bounded.
            let limit = scrollback_limit;
            // SAFETY: `handle` is valid and `GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES` expects `const size_t *`.
            let _ = unsafe {
                ffi::ghostty_terminal_set(
                    handle,
                    ffi::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
                    (&limit as *const usize).cast(),
                )
            };

            let mut render_state: ffi::GhosttyRenderState = std::ptr::null_mut();
            let mut row_iter: ffi::GhosttyRenderStateRowIterator = std::ptr::null_mut();
            let mut row_cells: ffi::GhosttyRenderStateRowCells = std::ptr::null_mut();
            // SAFETY: Allocating reusable render state & iterators with default allocator.
            unsafe {
                let _ = ffi::ghostty_render_state_new(std::ptr::null(), &mut render_state);
                let _ = ffi::ghostty_render_state_row_iterator_new(std::ptr::null(), &mut row_iter);
                let _ = ffi::ghostty_render_state_row_cells_new(std::ptr::null(), &mut row_cells);
            }

            Self {
                handle,
                render_state,
                row_iter,
                row_cells,
                cols,
                rows,
                scrollback_limit,
                _not_send_or_sync: PhantomData,
            }
        }

        #[cfg(not(has_libghostty_vt))]
        {
            Self {
                buffer: vec![String::new()],
                cols,
                rows,
                scrollback_limit,
                _not_send_or_sync: PhantomData,
            }
        }
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    pub fn scrollback_limit(&self) -> usize {
        self.scrollback_limit
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        self.cols = cols;
        self.rows = rows;

        #[cfg(has_libghostty_vt)]
        {
            // SAFETY: `self.handle` is a live `GhosttyTerminal` and `cols`/`rows` are >= 1.
            let _ = unsafe { ffi::ghostty_terminal_resize(self.handle, cols, rows, 0, 0) };
        }
    }

    /// Scrolls the viewport by `delta` rows (negative scrolls up into scrollback).
    pub fn scroll_delta(&mut self, delta: isize) {
        #[cfg(has_libghostty_vt)]
        {
            let behavior = ffi::GhosttyTerminalScrollViewport {
                tag: ffi::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA,
                value: ffi::GhosttyTerminalScrollViewportValue { delta },
            };
            // SAFETY: `self.handle` is a valid `GhosttyTerminal`.
            let _ = unsafe { ffi::ghostty_terminal_scroll_viewport(self.handle, behavior) };
        }
        #[cfg(not(has_libghostty_vt))]
        {
            let _ = delta;
        }
    }

    /// Snaps the viewport back to the active bottom area.
    pub fn scroll_bottom(&mut self) {
        #[cfg(has_libghostty_vt)]
        {
            let behavior = ffi::GhosttyTerminalScrollViewport {
                tag: ffi::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM,
                value: ffi::GhosttyTerminalScrollViewportValue { delta: 0 },
            };
            // SAFETY: `self.handle` is a valid `GhosttyTerminal`.
            let _ = unsafe { ffi::ghostty_terminal_scroll_viewport(self.handle, behavior) };
        }
    }

    /// Feeds raw PTY bytes into the `libghostty-vt` SIMD VT stream parser.
    pub fn feed_bytes(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }

        #[cfg(has_libghostty_vt)]
        {
            // SAFETY: `self.handle` is valid and `data` is a readable byte slice of length `data.len()`.
            unsafe {
                ffi::ghostty_terminal_vt_write(self.handle, data.as_ptr(), data.len());
            }
        }

        #[cfg(not(has_libghostty_vt))]
        {
            let text = String::from_utf8_lossy(data);
            for ch in text.chars() {
                match ch {
                    '\n' => {
                        self.buffer.push(String::new());
                        let max_lines = self.scrollback_limit.saturating_add(self.rows as usize);
                        if self.buffer.len() > max_lines {
                            let excess = self.buffer.len() - max_lines;
                            self.buffer.drain(0..excess);
                        }
                    }
                    '\r' => {}
                    c => {
                        if let Some(last) = self.buffer.last_mut() {
                            last.push(c);
                        }
                    }
                }
            }
        }
    }

    /// Captures a styled viewport snapshot (grouped into `StyledRun`s per row) plus plain text
    /// and cursor position.
    pub fn snapshot(&self) -> TerminalSnapshot {
        #[cfg(has_libghostty_vt)]
        {
            let mut cols: u16 = self.cols;
            let mut rows: u16 = self.rows;
            let mut cursor_col: u16 = 0;
            let mut cursor_row: u16 = 0;
            let mut cursor_visible = true;
            let mut styled_rows = Vec::new();

            if !self.render_state.is_null() && !self.row_iter.is_null() && !self.row_cells.is_null()
            {
                // SAFETY: `render_state`, `row_iter`, `row_cells`, and `handle` are valid,
                // owned exclusively by this `!Send`/`!Sync` `VtSurface`.
                unsafe {
                    if ffi::ghostty_render_state_update(self.render_state, self.handle)
                        == ffi::GHOSTTY_SUCCESS
                    {
                        let _ = ffi::ghostty_render_state_get(
                            self.render_state,
                            ffi::GHOSTTY_RENDER_STATE_DATA_COLS,
                            (&mut cols as *mut u16).cast(),
                        );
                        let _ = ffi::ghostty_render_state_get(
                            self.render_state,
                            ffi::GHOSTTY_RENDER_STATE_DATA_ROWS,
                            (&mut rows as *mut u16).cast(),
                        );
                        let _ = ffi::ghostty_render_state_get(
                            self.render_state,
                            ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VISIBLE,
                            (&mut cursor_visible as *mut bool).cast(),
                        );

                        let mut has_vp_cursor = false;
                        let _ = ffi::ghostty_render_state_get(
                            self.render_state,
                            ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_HAS_VALUE,
                            (&mut has_vp_cursor as *mut bool).cast(),
                        );
                        if has_vp_cursor {
                            let _ = ffi::ghostty_render_state_get(
                                self.render_state,
                                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_X,
                                (&mut cursor_col as *mut u16).cast(),
                            );
                            let _ = ffi::ghostty_render_state_get(
                                self.render_state,
                                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_Y,
                                (&mut cursor_row as *mut u16).cast(),
                            );
                        } else {
                            cursor_visible = false;
                        }

                        let mut iter_handle = self.row_iter;
                        if ffi::ghostty_render_state_get(
                            self.render_state,
                            ffi::GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                            (&mut iter_handle as *mut ffi::GhosttyRenderStateRowIterator).cast(),
                        ) == ffi::GHOSTTY_SUCCESS
                        {
                            styled_rows.reserve(rows as usize);
                            while ffi::ghostty_render_state_row_iterator_next(self.row_iter) {
                                let mut cells_handle = self.row_cells;
                                let mut runs: Vec<StyledRun> = Vec::new();
                                if ffi::ghostty_render_state_row_get(
                                    self.row_iter,
                                    ffi::GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                                    (&mut cells_handle as *mut ffi::GhosttyRenderStateRowCells)
                                        .cast(),
                                ) == ffi::GHOSTTY_SUCCESS
                                {
                                    let mut utf8_buf = [0u8; 32];
                                    while ffi::ghostty_render_state_row_cells_next(self.row_cells) {
                                        let mut buf = ffi::GhosttyBuffer {
                                            ptr: utf8_buf.as_mut_ptr(),
                                            cap: utf8_buf.len(),
                                            len: 0,
                                        };
                                        let _ = ffi::ghostty_render_state_row_cells_get(
                                            self.row_cells,
                                            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_UTF8,
                                            (&mut buf as *mut ffi::GhosttyBuffer).cast(),
                                        );

                                        let mut has_styling = false;
                                        let _ = ffi::ghostty_render_state_row_cells_get(
                                            self.row_cells,
                                            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_HAS_STYLING,
                                            (&mut has_styling as *mut bool).cast(),
                                        );

                                        let cell_style = if has_styling {
                                            read_cell_style(self.row_cells)
                                        } else {
                                            CellStyle::default()
                                        };

                                        let cell_str = if buf.len == 0 {
                                            " "
                                        } else {
                                            let n = buf.len.min(utf8_buf.len());
                                            std::str::from_utf8(&utf8_buf[..n]).unwrap_or(" ")
                                        };

                                        if let Some(last) = runs.last_mut()
                                            && last.style == cell_style
                                        {
                                            last.text.push_str(cell_str);
                                        } else {
                                            runs.push(StyledRun {
                                                text: cell_str.to_string(),
                                                style: cell_style,
                                            });
                                        }
                                    }
                                }
                                // Trim trailing unstyled spaces to keep DOM/layout minimal.
                                while let Some(last) = runs.last_mut() {
                                    if last.style == CellStyle::default() {
                                        let trimmed_len = last.text.trim_end_matches(' ').len();
                                        last.text.truncate(trimmed_len);
                                        if last.text.is_empty() {
                                            runs.pop();
                                        } else {
                                            break;
                                        }
                                    } else {
                                        break;
                                    }
                                }
                                styled_rows.push(runs);
                            }
                        }
                        let _ = ffi::ghostty_render_state_clean(self.render_state);
                    }
                }
            }

            let mut mode_cfg = ffi::GhosttyTerminalModeConfig {
                mode: ffi::GHOSTTY_MODE_BRACKETED_PASTE,
                value: false,
            };
            // SAFETY: `self.handle` is a live `GhosttyTerminal` and `mode_cfg` has the exact C layout.
            let bracketed_paste = unsafe {
                ffi::ghostty_terminal_get(
                    self.handle,
                    ffi::GHOSTTY_TERMINAL_DATA_MODE,
                    (&mut mode_cfg as *mut ffi::GhosttyTerminalModeConfig).cast(),
                ) == ffi::GHOSTTY_SUCCESS
                    && mode_cfg.value
            };

            let mut sb = ffi::GhosttyTerminalScrollbar {
                total: rows as u64,
                offset: 0,
                len: rows as u64,
            };
            // SAFETY: `self.handle` is a live `GhosttyTerminal` and `sb` matches `GhosttyTerminalScrollbar`.
            let _ = unsafe {
                ffi::ghostty_terminal_get(
                    self.handle,
                    ffi::GHOSTTY_TERMINAL_DATA_SCROLLBAR,
                    (&mut sb as *mut ffi::GhosttyTerminalScrollbar).cast(),
                )
            };

            let lines: Vec<String> = styled_rows
                .iter()
                .map(|row| row.iter().map(|r| r.text.as_str()).collect::<String>())
                .collect();

            TerminalSnapshot {
                cols,
                rows,
                cursor_col,
                cursor_row,
                cursor_visible,
                bracketed_paste,
                scrollbar_total: sb.total,
                scrollbar_offset: sb.offset,
                scrollbar_len: sb.len,
                lines,
                styled_rows,
            }
        }

        #[cfg(not(has_libghostty_vt))]
        {
            let total = self.buffer.len();
            let rows = self.rows as usize;
            let start = total.saturating_sub(rows);
            let lines = self.buffer[start..].to_vec();
            let styled_rows = lines
                .iter()
                .map(|l| {
                    vec![StyledRun {
                        text: l.clone(),
                        style: CellStyle::default(),
                    }]
                })
                .collect();
            let cursor_row = lines.len().saturating_sub(1) as u16;
            let cursor_col = lines
                .last()
                .map(|l| l.chars().count().min(self.cols as usize) as u16)
                .unwrap_or(0);

            TerminalSnapshot {
                cols: self.cols,
                rows: self.rows,
                cursor_col,
                cursor_row,
                cursor_visible: true,
                bracketed_paste: false,
                scrollbar_total: total.max(rows) as u64,
                scrollbar_offset: start as u64,
                scrollbar_len: rows as u64,
                lines,
                styled_rows,
            }
        }
    }
}

#[cfg(has_libghostty_vt)]
unsafe fn read_cell_style(cells: ffi::GhosttyRenderStateRowCells) -> CellStyle {
    let mut style_raw = std::mem::MaybeUninit::<ffi::GhosttyStyle>::zeroed();
    let mut fg_raw = ffi::GhosttyColorRgb::default();
    let mut bg_raw = ffi::GhosttyColorRgb::default();

    // SAFETY: Caller guarantees `cells` is positioned on a valid cell.
    let style_rc = unsafe {
        ffi::ghostty_render_state_row_cells_get(
            cells,
            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
            style_raw.as_mut_ptr().cast(),
        )
    };
    let fg_rc = unsafe {
        ffi::ghostty_render_state_row_cells_get(
            cells,
            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR,
            (&mut fg_raw as *mut ffi::GhosttyColorRgb).cast(),
        )
    };
    let bg_rc = unsafe {
        ffi::ghostty_render_state_row_cells_get(
            cells,
            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR,
            (&mut bg_raw as *mut ffi::GhosttyColorRgb).cast(),
        )
    };

    let flags = if style_rc == ffi::GHOSTTY_SUCCESS {
        // SAFETY: `ghostty_render_state_row_cells_get` initialized `style_raw` on success.
        unsafe { style_raw.assume_init() }.flags
    } else {
        0
    };

    CellStyle {
        fg: (fg_rc == ffi::GHOSTTY_SUCCESS).then_some(RgbColor {
            r: fg_raw.r,
            g: fg_raw.g,
            b: fg_raw.b,
        }),
        bg: (bg_rc == ffi::GHOSTTY_SUCCESS).then_some(RgbColor {
            r: bg_raw.r,
            g: bg_raw.g,
            b: bg_raw.b,
        }),
        bold: (flags & ffi::GHOSTTY_STYLE_FLAG_BOLD) != 0,
        italic: (flags & ffi::GHOSTTY_STYLE_FLAG_ITALIC) != 0,
        faint: (flags & ffi::GHOSTTY_STYLE_FLAG_FAINT) != 0,
        underline: (flags & ffi::GHOSTTY_STYLE_UNDERLINE_MASK) != 0,
        inverse: (flags & ffi::GHOSTTY_STYLE_FLAG_INVERSE) != 0,
    }
}

#[cfg(has_libghostty_vt)]
impl Drop for VtSurface {
    fn drop(&mut self) {
        // SAFETY: Each handle was created once by its `*_new` constructor and freed once here.
        unsafe {
            if !self.row_cells.is_null() {
                ffi::ghostty_render_state_row_cells_free(self.row_cells);
                self.row_cells = std::ptr::null_mut();
            }
            if !self.row_iter.is_null() {
                ffi::ghostty_render_state_row_iterator_free(self.row_iter);
                self.row_iter = std::ptr::null_mut();
            }
            if !self.render_state.is_null() {
                ffi::ghostty_render_state_free(self.render_state);
                self.render_state = std::ptr::null_mut();
            }
            if !self.handle.is_null() {
                ffi::ghostty_terminal_free(self.handle);
                self.handle = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vt_surface_parses_ansi_and_tracks_cursor() {
        let mut vt = VtSurface::new(80, 24, 1_000);
        vt.feed_bytes(b"Hello, \x1b[1;32mShellbay\x1b[0m!\r\nSecond line");
        let snap = vt.snapshot();

        assert_eq!(snap.cols, 80);
        assert_eq!(snap.rows, 24);
        assert!(snap.cursor_visible);
        assert_eq!(
            snap.lines.first().map(String::as_str),
            Some("Hello, Shellbay!")
        );
        assert_eq!(snap.lines.get(1).map(String::as_str), Some("Second line"));

        if HAS_LIBGHOSTTY_VT {
            assert_eq!(snap.cursor_row, 1);
            assert_eq!(snap.cursor_col, "Second line".len() as u16);
            // Verify styled run captured bold green for "Shellbay"
            let first_row = &snap.styled_rows[0];
            assert!(
                first_row
                    .iter()
                    .any(|r| r.text == "Shellbay" && r.style.bold && r.style.fg.is_some())
            );
        }
    }

    #[test]
    fn paste_safety_flags_newlines_and_breakout_sequences() {
        assert!(is_paste_safe("echo hello"));
        assert!(!is_paste_safe("echo hello\nrm -rf /"));
        assert!(!is_paste_safe("bad\x1b[201~inject"));
    }

    #[test]
    fn bracketed_paste_mode_tracks_dec_2004_and_raw_password_paste() {
        let mut vt = VtSurface::new(80, 24, 500);
        // Default (SSH password prompt): DEC 2004 is off -> raw bytes without ESC[200~.
        assert!(!vt.snapshot().bracketed_paste);
        assert_eq!(encode_paste("s3cr3t!Pass", false), b"s3cr3t!Pass");

        if HAS_LIBGHOSTTY_VT {
            vt.feed_bytes(b"\x1b[?2004h");
            assert!(vt.snapshot().bracketed_paste);
            assert_eq!(encode_paste("ls -la", true), b"\x1b[200~ls -la\x1b[201~");

            vt.feed_bytes(b"\x1b[?2004l");
            assert!(!vt.snapshot().bracketed_paste);
        }
    }

    #[cfg(has_libghostty_vt)]
    #[test]
    fn libghostty_vt_links_and_reports_version_and_simd() {
        const { assert!(HAS_LIBGHOSTTY_VT) };
        assert_eq!(libghostty_version(), Some("1.0.1"));
        assert!(libghostty_has_simd());

        let mut vt = VtSurface::new(40, 10, 500);
        vt.resize(120, 32);
        let snap = vt.snapshot();
        assert_eq!(snap.cols, 120);
        assert_eq!(snap.rows, 32);
    }

    #[test]
    fn vt_surface_handles_high_throughput_with_bounded_scrollback() {
        let mut vt = VtSurface::new(80, 24, 1_000);
        let chunk = "\x1b[32m[INFO]\x1b[0m streaming high-throughput log line 0123456789abcdef\r\n"
            .repeat(500);
        let start = std::time::Instant::now();
        for _ in 0..40 {
            vt.feed_bytes(chunk.as_bytes());
        }
        let elapsed = start.elapsed();
        let snap = vt.snapshot();
        assert_eq!(snap.rows, 24);
        assert!(
            snap.lines
                .iter()
                .any(|l| l.contains("streaming high-throughput log line")),
            "expected streamed output in final viewport"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "20,000 styled lines should parse well under 2s; took {elapsed:?}"
        );
        assert!(snap.has_scroll_overflow());
        assert!(snap.scrollbar_total > snap.scrollbar_len);

        let bottom_offset = snap.scrollbar_offset;
        vt.scroll_delta(-10);
        let scrolled = vt.snapshot();
        assert!(scrolled.scrollbar_offset < bottom_offset);
    }
}
