//! Shared selection of read-only preview text, using the original desktop layout probes.
use crate::theme;
use gpui::{
    Bounds, HighlightStyle, Hsla, Pixels, Point, ScrollHandle, SharedString, StyledText,
    TextLayout, TextRun, canvas, div, point, prelude::*, px,
};
use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc};
/// A place in a surface's text: a piece, and a byte offset in its text (past its end means its
/// end).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    /// Piece in reading order.
    pub piece: usize,
    /// Byte offset within the piece.
    pub offset: usize,
}

/// A piece of text placed in the last frame, or a row of one too long to place whole.
struct Drawn {
    /// The piece's whole text
    whole: SharedString,
    /// What `layout` lays out: `whole`, or the row of it
    text: SharedString,
    layout: TextLayout,
}

#[derive(Default)]
struct State {
    /// The pieces placed in the last frame, by number and the offset they were drawn from.
    drawn: BTreeMap<(usize, usize), Drawn>,
    /// Documents: every piece's text, in order, for copying (a text file's lines are its own).
    texts: Vec<SharedString>,
    /// Where the selection started; `None` without one.
    anchor: Option<Spot>,
    /// Where it ends: the spot the pointer is at while dragging.
    head: Spot,
    /// The left button went down on the text and is still down.
    held: bool,
    /// Where the last press on the text was, until the pane's own press handler sees it.
    pressed_at: Option<Point<Pixels>>,
}

/// The text selected on one surface (the side pane or Quick Look), shared with the elements that
/// draw its pieces.
#[derive(Clone, Default)]
pub struct TextSelect(Rc<RefCell<State>>);

impl TextSelect {
    /// A new frame of the surface is built: its pieces are placed again.
    pub fn begin_frame(&self) {
        let mut state = self.0.borrow_mut();
        state.drawn.clear();
        state.texts.clear();
    }

    /// A document's next piece, `text`: its number, the text kept for copying.
    pub fn piece(&self, text: &SharedString) -> usize {
        let mut state = self.0.borrow_mut();
        state.texts.push(text.clone());
        state.texts.len() - 1
    }

    /// The pieces of the document drawn last.
    pub fn pieces(&self) -> usize {
        self.0.borrow().texts.len()
    }

    /// The selection, in text order, unless it is empty.
    pub fn selected(&self) -> Option<(Spot, Spot)> {
        let (anchor, head) = {
            let state = self.0.borrow();
            (state.anchor?, state.head)
        };
        (anchor != head).then(|| (anchor.min(head), anchor.max(head)))
    }

    /// The bytes of piece `piece`, whose text is `text`, that are selected.
    pub fn range_in(&self, piece: usize, text: &str) -> Option<Range<usize>> {
        let (from, to) = self.selected()?;
        if piece < from.piece || piece > to.piece {
            return None;
        }
        let start = if piece == from.piece {
            text.floor_char_boundary(from.offset.min(text.len()))
        } else {
            0
        };
        let end = if piece == to.piece {
            text.floor_char_boundary(to.offset.min(text.len()))
        } else {
            text.len()
        };
        (start < end).then_some(start..end)
    }

    /// An empty box over piece `piece`'s text element that, once the element is placed, records
    /// where it is, so a press can be mapped to the piece. Goes right after the element, in a
    /// parent that is `relative`.
    pub fn probe(
        &self,
        piece: usize,
        text: SharedString,
        layout: TextLayout,
    ) -> impl IntoElement + use<> {
        self.probe_row(piece, text.clone(), 0, text, layout)
    }

    /// [`Self::probe`] for a row of a long piece: `row`, from byte `start` of its text `whole`.
    pub fn probe_row(
        &self,
        piece: usize,
        whole: SharedString,
        start: usize,
        row: SharedString,
        layout: TextLayout,
    ) -> impl IntoElement + use<> {
        let select = self.clone();
        // The text element before it in the same parent is placed first, so its layout knows
        // where it is by now.
        canvas(
            move |_, _, _| {
                let drawn = Drawn {
                    whole,
                    text: row,
                    layout,
                };
                select.0.borrow_mut().drawn.insert((piece, start), drawn);
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The spot at `at`, in the drawn piece there or the nearest one; and that piece's text.
    fn spot_at(&self, at: Point<Pixels>) -> Option<(Spot, SharedString)> {
        let state = self.0.borrow();
        let (&(piece, start), drawn) = state
            .drawn
            .iter()
            .min_by_key(|(_, drawn)| distance(drawn.layout.bounds(), at))?;
        let offset = start + index_at(&drawn.layout, &drawn.text, at);
        Some((Spot { piece, offset }, drawn.whole.clone()))
    }

    /// The left button went down at `at` on the text, the `clicks`th time in a row: a click starts
    /// a selection there (Shift extends the one there is), a double click takes the word, a
    /// triple click the whole piece. Whether anything changed.
    pub fn press(&self, at: Point<Pixels>, clicks: usize, shift: bool) -> bool {
        let Some((spot, text)) = self.spot_at(at) else {
            return false;
        };
        let mut state = self.0.borrow_mut();
        let piece = spot.piece;
        match clicks {
            2 if !shift => {
                let word = crate::text_input::word_at(&text, spot.offset.min(text.len()));
                state.anchor = Some(Spot {
                    piece,
                    offset: word.start,
                });
                state.head = Spot {
                    piece,
                    offset: word.end,
                };
                state.held = false;
            }
            3.. if !shift => {
                state.anchor = Some(Spot { piece, offset: 0 });
                state.head = Spot {
                    piece,
                    offset: text.len(),
                };
                state.held = false;
            }
            _ if shift && state.anchor.is_some() => {
                state.head = spot;
                state.held = true;
            }
            _ => {
                state.anchor = Some(spot);
                state.head = spot;
                state.held = true;
            }
        }
        drop(state);
        true
    }

    /// The pointer moved to `at` with the button down: the selection follows it. Whether it
    /// changed.
    pub fn drag(&self, at: Point<Pixels>) -> bool {
        if !self.held() {
            return false;
        }
        let Some((spot, _)) = self.spot_at(at) else {
            return false;
        };
        std::mem::replace(&mut self.0.borrow_mut().head, spot) != spot
    }

    /// The button went up.
    pub fn release(&self) {
        self.0.borrow_mut().held = false;
    }

    /// A drag of the selection is under way.
    pub fn held(&self) -> bool {
        self.0.borrow().held
    }

    /// Drops the selection; whether there was one.
    pub fn clear(&self) -> bool {
        let mut state = self.0.borrow_mut();
        state.held = false;
        state.head = Spot::default();
        state.anchor.take().is_some()
    }

    /// Selects everything up to the end of piece `last`.
    pub fn select_all(&self, last: usize) {
        let mut state = self.0.borrow_mut();
        state.anchor = Some(Spot::default());
        state.head = Spot {
            piece: last,
            offset: usize::MAX,
        };
        state.held = false;
    }

    /// A press on the text at `at`, for the pane to recognize when it sees the same press.
    pub fn note_press(&self, at: Point<Pixels>) {
        self.0.borrow_mut().pressed_at = Some(at);
    }

    /// Whether the press at `at` was one on the text ([`Self::note_press`]).
    pub fn pressed_here(&self, at: Point<Pixels>) -> bool {
        self.0.borrow_mut().pressed_at.take() == Some(at)
    }

    /// A document's selected text, its pieces joined with line breaks.
    pub fn recorded_text(&self, from: Spot, to: Spot) -> String {
        let state = self.0.borrow();
        let mut out = String::new();
        let last = to.piece.min(state.texts.len().saturating_sub(1));
        for (piece, text) in state
            .texts
            .iter()
            .enumerate()
            .take(last + 1)
            .skip(from.piece)
        {
            let start = if piece == from.piece {
                text.floor_char_boundary(from.offset.min(text.len()))
            } else {
                0
            };
            let end = if piece == to.piece {
                text.floor_char_boundary(to.offset.min(text.len()))
            } else {
                text.len()
            };
            if piece > from.piece {
                out.push_str("\r\n");
            }
            out.push_str(text.get(start..end.max(start)).unwrap_or_default());
        }
        drop(state);
        out
    }
}

/// How far `at` is from `bounds`: up or down first, then sideways.
fn distance(bounds: Bounds<Pixels>, at: Point<Pixels>) -> (Pixels, Pixels) {
    let off = |v: Pixels, low: Pixels, high: Pixels| {
        if v < low {
            low - v
        } else if v > high {
            v - high
        } else {
            Pixels::ZERO
        }
    };
    (
        off(at.y, bounds.top(), bounds.bottom()),
        off(at.x, bounds.left(), bounds.right()),
    )
}

/// The offset in `text`, laid out in `layout`, closest to `at`: on the row at that height (the
/// first or last row above or below the text), at that place across.
fn index_at(layout: &TextLayout, text: &str, at: Point<Pixels>) -> usize {
    let bounds = layout.bounds();
    let line_h = layout.line_height();
    let lines = layout.line_layouts();
    let mut top = bounds.top();
    let mut start = 0;
    for (ix, line) in lines.iter().enumerate() {
        let height = line.size(line_h).height;
        if at.y < top + height || ix + 1 == lines.len() {
            let x = at.x - bounds.left();
            let y = (at.y - top).clamp(Pixels::ZERO, (height - px(1.)).max(Pixels::ZERO));
            let end = (start + line.len()).min(text.len());
            // A line that doesn't wrap is placed as a text box places its caret, so right-to-left
            // text is hit where it is drawn.
            let offset = if line.wrap_boundaries().is_empty() {
                crate::text_input::offset_in_layout(
                    &line.unwrapped_layout,
                    text.get(start..end).unwrap_or_default(),
                    x,
                )
            } else {
                match line.closest_index_for_position(point(x, y), line_h) {
                    Ok(offset) | Err(offset) => offset,
                }
            };
            return text.floor_char_boundary((start + offset).min(text.len()));
        }
        top += height;
        start += line.len() + 1;
    }
    0
}

/// `marks` (in order, apart) with the selected bytes `selected` behind the selection color: the
/// marks are cut where the selection starts and ends.
pub fn select_highlights(
    marks: Vec<(Range<usize>, HighlightStyle)>,
    selected: Option<Range<usize>>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let Some(selected) = selected.filter(|s| !s.is_empty()) else {
        return marks;
    };
    let color: Hsla = theme::text_selection().into();
    let mut out = Vec::with_capacity(marks.len() + 2);
    // The part of the selection in a stretch with no mark.
    let bare = |from: usize, to: usize, out: &mut Vec<(Range<usize>, HighlightStyle)>| {
        let (start, end) = (from.max(selected.start), to.min(selected.end));
        if start < end {
            out.push((
                start..end,
                HighlightStyle {
                    background_color: Some(color),
                    ..HighlightStyle::default()
                },
            ));
        }
    };
    let mut at = 0;
    for (range, style) in marks {
        bare(at, range.start, &mut out);
        let cuts = [
            range.start,
            selected.start.clamp(range.start, range.end),
            selected.end.clamp(range.start, range.end),
            range.end,
        ];
        for pair in cuts.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if start >= end {
                continue;
            }
            let inside = start >= selected.start && end <= selected.end;
            out.push((
                start..end,
                if inside {
                    HighlightStyle {
                        background_color: Some(color),
                        ..style
                    }
                } else {
                    style
                },
            ));
        }
        at = range.end;
    }
    bare(at, selected.end, &mut out);
    out
}

/// `runs` with the selected bytes `selected` behind the selection color: runs are cut where the
/// selection starts and ends.
pub fn select_runs(runs: Vec<TextRun>, selected: Option<Range<usize>>) -> Vec<TextRun> {
    let Some(selected) = selected.filter(|s| !s.is_empty()) else {
        return runs;
    };
    let color: Hsla = theme::text_selection().into();
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut at = 0;
    for run in runs {
        let (start, end) = (at, at + run.len);
        at = end;
        let cuts = [
            start,
            selected.start.clamp(start, end),
            selected.end.clamp(start, end),
            end,
        ];
        for pair in cuts.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            if from >= to {
                continue;
            }
            let mut part = run.clone();
            part.len = to - from;
            if from >= selected.start && to <= selected.end {
                part.background_color = Some(color);
            }
            out.push(part);
        }
    }
    out
}

/// A document's piece of text, `text` with its `marks`, which can be selected on `select`'s
/// surface.
pub fn text_piece(
    select: &TextSelect,
    text: SharedString,
    marks: Vec<(Range<usize>, HighlightStyle)>,
) -> gpui::Div {
    let piece = select.piece(&text);
    let selected = select.range_in(piece, &text);
    let styled = StyledText::new(text.clone()).with_highlights(select_highlights(marks, selected));
    let probe = select.probe(piece, text, styled.layout().clone());
    div().relative().child(styled).child(probe)
}

/// While a selection is dragged past the top or bottom of the text, the text scrolls by as much,
/// so the drag reaches what was out of view. Whether it scrolled.
pub fn follow_edge(scroll: &ScrollHandle, at: Point<Pixels>) -> bool {
    let view = scroll.bounds();
    let past = if at.y < view.top() {
        at.y - view.top()
    } else if at.y > view.bottom() {
        at.y - view.bottom()
    } else {
        return false;
    };
    let offset = scroll.offset();
    let y = (offset.y - past).clamp(-scroll.max_offset().y, Pixels::ZERO);
    if y == offset.y {
        return false;
    }
    scroll.set_offset(point(offset.x, y));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bg() -> HighlightStyle {
        HighlightStyle {
            background_color: Some(theme::text_selection().into()),
            ..HighlightStyle::default()
        }
    }

    /// A selection across a mark cuts it: the selected part keeps the mark's color and gets the
    /// selection's background; unmarked selected text gets the background alone.
    #[test]
    fn a_selection_cuts_the_marks_it_crosses() {
        let red = HighlightStyle {
            color: Some(gpui::red()),
            ..HighlightStyle::default()
        };
        let out = select_highlights(vec![(2..6, red)], Some(4..9));
        assert_eq!(
            out,
            [
                (2..4, red),
                (
                    4..6,
                    HighlightStyle {
                        color: Some(gpui::red()),
                        ..bg()
                    }
                ),
                (6..9, bg()),
            ]
        );
        assert_eq!(select_highlights(vec![(2..6, red)], None), [(2..6, red)]);
        assert_eq!(select_highlights(Vec::new(), Some(0..3)), [(0..3, bg())]);
    }

    /// Spots order by piece, then by offset, so a drag upward selects the same text.
    #[test]
    fn a_selection_reads_in_text_order() {
        let select = TextSelect::default();
        {
            let mut state = select.0.borrow_mut();
            state.anchor = Some(Spot {
                piece: 3,
                offset: 2,
            });
            state.head = Spot {
                piece: 1,
                offset: 5,
            };
        }
        let (from, to) = select.selected().expect("a selection");
        assert_eq!((from.piece, to.piece), (1, 3));
        assert_eq!(select.range_in(1, "0123456789"), Some(5..10));
        assert_eq!(select.range_in(2, "abc"), Some(0..3));
        assert_eq!(select.range_in(3, "abcdef"), Some(0..2));
        assert_eq!(select.range_in(4, "abc"), None);
        for text in ["zero", "one-xyz", "two", "three"] {
            select.piece(&SharedString::from(text));
        }
        assert_eq!(select.recorded_text(from, to), "yz\r\ntwo\r\nth");
    }
}
