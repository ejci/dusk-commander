//! A single-line text field with full macOS text input (IME, dead keys, the character palette)
//! through GPUI's `EntityInputHandler`. Adapted from GPUI's `examples/input.rs` (Apache-2.0).

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, GlobalElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, div,
    fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::actions::{
    InputBackspace, InputCopy, InputCut, InputDelete, InputEnd, InputHome, InputLeft, InputPaste, InputRedo,
    InputRight, InputSelectAll, InputSelectLeft, InputSelectRight, InputUndo, ShowCharacterPalette,
};
use crate::theme::Theme;

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// How far the line is scrolled left so the caret stays in view (long paths).
    scroll_x: Pixels,
    is_selecting: bool,
    placeholder: Option<SharedString>,
    /// No border or background: the field sits inside a bar that draws its own.
    bare: bool,
    /// A password field: shows a dot per character and never copies to the clipboard.
    secret: bool,
    /// Text undo (`Cmd+Z` inside the field, SPEC §2.2): earlier states, and undone ones.
    history: Vec<(SharedString, Range<usize>)>,
    future: Vec<(SharedString, Range<usize>)>,
    /// The last edit was plain typing, so the next keystroke joins its undo step.
    typing: bool,
}

const DOT: &str = "•";

/// Emitted whenever the text changes, including IME composition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    Changed,
}

impl gpui::EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    /// A field holding `text`, with `selected` (byte offsets) selected.
    pub fn new(text: &str, selected: Range<usize>, cx: &mut Context<Self>) -> Self {
        let selected = selected.start.min(text.len())..selected.end.min(text.len());
        Self {
            focus_handle: cx.focus_handle(),
            content: SharedString::from(text.to_string()),
            selected_range: selected,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.),
            is_selecting: false,
            placeholder: None,
            bare: false,
            secret: false,
            history: Vec::new(),
            future: Vec::new(),
            typing: false,
        }
    }

    /// Masks the text (a password field).
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    /// Clears the text, e.g. after a password was used.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_text("", cx);
    }

    /// A content offset in the shown line (the same unless the field is secret).
    fn text_to_display(&self, offset: usize) -> usize {
        if !self.secret {
            return offset;
        }
        self.content[..offset.min(self.content.len())].chars().count() * DOT.len()
    }

    /// The content offset for an offset in the shown line.
    fn display_to_text(&self, offset: usize) -> usize {
        if !self.secret {
            return offset;
        }
        let n = offset / DOT.len();
        self.content.char_indices().nth(n).map_or(self.content.len(), |(i, _)| i)
    }

    pub fn with_placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = Some(text.into());
        self
    }

    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Saves the state before an edit for undo. Consecutive typing is one step.
    fn remember(&mut self, typing: bool) {
        // Passwords are never kept around, not even for undo.
        if self.secret {
            return;
        }
        if !(typing && self.typing) {
            self.history.push((self.content.clone(), self.selected_range.clone()));
            if self.history.len() > 200 {
                self.history.remove(0);
            }
        }
        self.typing = typing;
        self.future.clear();
    }

    fn undo(&mut self, _: &InputUndo, _: &mut Window, cx: &mut Context<Self>) {
        if self.secret {
            return;
        }
        if let Some((text, range)) = self.history.pop() {
            self.future.push((std::mem::replace(&mut self.content, text), self.selected_range.clone()));
            self.selected_range = range;
            self.marked_range = None;
            self.typing = false;
            cx.emit(InputEvent::Changed);
            cx.notify();
        }
    }

    fn redo(&mut self, _: &InputRedo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((text, range)) = self.future.pop() {
            self.history.push((std::mem::replace(&mut self.content, text), self.selected_range.clone()));
            self.selected_range = range;
            self.marked_range = None;
            self.typing = false;
            cx.emit(InputEvent::Changed);
            cx.notify();
        }
    }

    /// Replaces the whole text and puts the caret at the end.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.history.clear();
        self.future.clear();
        self.typing = false;
        self.content = SharedString::from(text.to_string());
        self.selected_range = text.len()..text.len();
        self.marked_range = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn left(&mut self, _: &InputLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }

    fn right(&mut self, _: &InputRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }

    fn select_left(&mut self, _: &InputSelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &InputSelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_all(&mut self, _: &InputSelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx)
    }

    fn home(&mut self, _: &InputHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &InputEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn backspace(&mut self, _: &InputBackspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &InputDelete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = true;
        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn show_character_palette(&mut self, _: &ShowCharacterPalette, window: &mut Window, _: &mut Context<Self>) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &InputPaste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let replacement = if self.secret { "" } else { " " };
            let clean = text.replace("\r\n", replacement).replace(['\r', '\n'], replacement);
            self.replace_text_in_range(None, &clean, window, cx);
        }
    }

    fn copy(&mut self, _: &InputCopy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.secret {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
        }
    }

    fn cut(&mut self, _: &InputCut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.secret {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed { self.selected_range.start } else { self.selected_range.end }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref()) else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        self.display_to_text(line.closest_index_for_x(position.x - bounds.left() + self.scroll_x))
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let (mut utf8, mut utf16) = (0, 0);
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let (mut utf16, mut utf8) = (0, 0);
        for ch in self.content.chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            utf16 += ch.len_utf16();
        }
        utf16
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).rev().find_map(|(i, _)| (i < offset).then_some(i)).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).find_map(|(i, _)| (i > offset).then_some(i)).unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        if self.secret {
            Some(DOT.repeat(self.content[range].chars().count()))
        } else {
            Some(self.content[range].to_string())
        }
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected_range), reversed: self.selection_reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let typing = range.is_empty() && !new_text.is_empty() && !new_text.contains(char::is_whitespace);
        if self.marked_range.is_none() {
            self.remember(typing);
        }
        self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.marked_range.take();
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
        self.marked_range = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .map(|r| r.start + range.start..r.end + range.start)
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(bounds.left() - self.scroll_x + layout.x_for_index(self.text_to_display(range.start)), bounds.top()),
            point(bounds.left() - self.scroll_x + layout.x_for_index(self.text_to_display(range.end)), bounds.bottom()),
        ))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&p)?;
        let layout = self.last_layout.as_ref()?;
        let utf8 = self.display_to_text(layout.index_for_x(line_point.x + self.scroll_x)?);
        Some(self.offset_to_utf16(utf8))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
    /// The line is the placeholder, not the content.
    placeholder: bool,
    scroll: Pixels,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let theme = Theme::get(cx);
        let input = self.input.read(cx);
        let content = if input.secret {
            SharedString::from(DOT.repeat(input.content.chars().count()))
        } else {
            input.content.clone()
        };
        let selected_range =
            input.text_to_display(input.selected_range.start)..input.text_to_display(input.selected_range.end);
        let cursor = input.text_to_display(input.cursor_offset());
        let marked_range =
            input.marked_range.as_ref().map(|m| input.text_to_display(m.start)..input.text_to_display(m.end));
        let style = window.text_style();
        if content.is_empty()
            && input.marked_range.is_none()
            && let Some(placeholder) = input.placeholder.clone()
        {
            let run = TextRun {
                len: placeholder.len(),
                font: style.font(),
                color: theme.text_tertiary,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let font_size = style.font_size.to_pixels(window.rem_size());
            let line = window.text_system().shape_line(placeholder, font_size, &[run], None);
            let caret = Bounds::new(point(bounds.left(), bounds.top()), size(px(1.5), bounds.size.height));
            return PrepaintState {
                line: Some(line),
                cursor: Some(fill(caret, theme.accent)),
                selection: None,
                placeholder: true,
                scroll: px(0.),
            };
        }
        let run = TextRun {
            len: content.len(),
            font: style.font(),
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked) = marked_range.as_ref() {
            vec![
                TextRun { len: marked.start, ..run.clone() },
                TextRun {
                    len: marked.end - marked.start,
                    underline: Some(UnderlineStyle { color: Some(run.color), thickness: px(1.0), wavy: false }),
                    ..run.clone()
                },
                TextRun { len: content.len() - marked.end, ..run },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect()
        } else {
            vec![run]
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(content, font_size, &runs, None);
        let cursor_pos = line.x_for_index(cursor);
        // Scroll just enough to keep the caret inside the field, and no further than the text.
        let width = bounds.size.width - px(2.);
        let mut scroll = input.scroll_x;
        if cursor_pos - scroll > width {
            scroll = cursor_pos - width;
        }
        if cursor_pos < scroll {
            scroll = cursor_pos;
        }
        let most = line.width - width;
        if scroll > most {
            scroll = most;
        }
        if scroll < px(0.) {
            scroll = px(0.);
        }
        let left = bounds.left() - scroll;
        let (selection, cursor) = if selected_range.is_empty() {
            let caret = Bounds::new(point(left + cursor_pos, bounds.top()), size(px(1.5), bounds.size.height));
            (None, Some(fill(caret, theme.accent)))
        } else {
            let sel = Bounds::from_corners(
                point(left + line.x_for_index(selected_range.start), bounds.top()),
                point(left + line.x_for_index(selected_range.end), bounds.bottom()),
            );
            (Some(fill(sel, theme.marked_bg)), None)
        };
        PrepaintState { line: Some(line), cursor, selection, placeholder: false, scroll }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let line = prepaint.line.take().expect("prepaint shapes the line");
        let scroll = prepaint.scroll;
        // Text past the field's edge is clipped (it used to draw over the buttons beside it).
        let mask = gpui::ContentMask {
            bounds: Bounds::new(bounds.origin, size(bounds.size.width + px(2.), bounds.size.height)),
        };
        window.with_content_mask(Some(mask), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection)
            }
            let _ = line.paint(point(bounds.left() - scroll, bounds.top()), window.line_height(), window, cx);
            if focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
        let placeholder = prepaint.placeholder;
        self.input.update(cx, |input, _| {
            input.scroll_x = scroll;
            input.last_layout = (!placeholder).then_some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        // Only the field being typed in gets the accent border, as in macOS.
        let focused = self.focus_handle.is_focused(window);
        div()
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .w_full()
            .when(!self.bare, |d| {
                d.px_2()
                    .py_1()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if focused { theme.accent } else { theme.border })
                    .bg(theme.pane_bg)
            })
            .text_color(theme.text)
            .text_size(px(13.))
            .line_height(px(18.))
            .child(TextElement { input: cx.entity() })
    }
}
