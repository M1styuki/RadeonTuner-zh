use super::{
    Panel,
    motion::{pointer_feedback, smooth_value},
    shape::{ContinuousCorners as _, focus_ring_layer},
};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::{
    Bounds, Context, Div, ElementId, Entity, FocusHandle, InteractiveElement as _, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Size,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, size,
};
use std::{cell::Cell, rc::Rc, time::Duration};

const THUMB_RADIUS: f32 = 8.;
const SLIDER_HEIGHT: f32 = 28.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SliderSlot {
    pub value: i32,
    pub min: i32,
    pub max: i32,
}

fn group_bounds(slots: &[SliderSlot], changed: usize, gap: i32) -> (i32, i32) {
    let low = (0..=changed)
        .map(|j| {
            let delta = (changed - j) as i32;
            slots[j].min.saturating_add(delta.saturating_mul(gap))
        })
        .max()
        .unwrap_or(slots[changed].min);
    let high = (changed..slots.len())
        .map(|j| {
            let delta = (j - changed) as i32;
            slots[j].max.saturating_sub(delta.saturating_mul(gap))
        })
        .min()
        .unwrap_or(slots[changed].max);
    (low, high)
}

pub(super) fn validate_group_sliders(
    slots: &mut [SliderSlot],
    changed: usize,
    desired: i32,
    offset: i32,
) {
    let n = slots.len();
    if n == 0 || changed >= n {
        return;
    }
    let gap = [offset.max(0), 1, 0].into_iter().find(|&gap| {
        let (low, high) = group_bounds(slots, changed, gap);
        low <= high
    });
    let Some(gap) = gap else {
        let s = &mut slots[changed];
        if s.min <= s.max {
            s.value = desired.clamp(s.min, s.max);
        }
        return;
    };
    let (low, high) = group_bounds(slots, changed, gap);
    slots[changed].value = desired.clamp(low, high);

    for i in (1..=changed).rev() {
        let limit = slots[i].value.saturating_sub(gap).min(slots[i - 1].max);
        if slots[i - 1].value > limit {
            slots[i - 1].value = limit.max(slots[i - 1].min);
        }
    }

    for i in (changed + 1)..n {
        let limit = slots[i - 1].value.saturating_add(gap).max(slots[i].min);
        if slots[i].value < limit {
            slots[i].value = limit.min(slots[i].max);
        }
    }
}

fn parse_numeric_value(text: &str, gamma: bool, min: i32, max: i32, step: i32) -> Option<i32> {
    if gamma {
        let value = text.parse::<f64>().ok()?;
        if !value.is_finite() {
            return None;
        }
        return Some((value * 100.0).round().clamp(min as f64, max as f64) as i32);
    }
    let value = text.parse::<i64>().ok()?.clamp(min as i64, max as i64);
    let step = step.max(1) as i64;
    let snapped = min as i64 + ((value - min as i64 + step / 2) / step) * step;
    Some(snapped.clamp(min as i64, max as i64) as i32)
}

#[derive(Default, Clone, Copy)]
struct SliderPointerState {
    hovered: bool,
    dragged: bool,
}

fn slider_fraction(bounds: Bounds<Pixels>, x: Pixels) -> f32 {
    let inset = px(THUMB_RADIUS);
    let travel = (bounds.size.width - inset * 2.).max(px(1.));
    (x - bounds.origin.x - inset) / travel
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Field {
    Tuning(usize),
    Video(usize),
    Display(usize),
    Custom(usize),
    Gamma(usize),
    Frame(usize),
}

pub(super) struct Edit {
    field: Field,
    text: String,
    anchor: usize,
    cursor: usize,
    min: i32,
    max: i32,
    step: i32,
    focus: FocusHandle,
    _blur: Subscription,
}
impl Edit {
    fn replace(&mut self, mut insert: &str) {
        insert = insert.trim();
        let a = self.anchor.min(self.cursor);
        let b = self.anchor.max(self.cursor);
        let mut text = self.text.clone();
        text.replace_range(a..b, insert);
        if text.len() > 12
            || !(matches!(self.field, Field::Gamma(_))
                && text.bytes().all(|c| c.is_ascii_digit() || c == b'.')
                && text.matches('.').count() <= 1)
                && !text
                    .strip_prefix('-')
                    .unwrap_or(&text)
                    .bytes()
                    .all(|c| c.is_ascii_digit())
        {
            return;
        }
        self.cursor = a + insert.len();
        self.anchor = self.cursor;
        self.text = text;
    }
    fn value(&self) -> Option<i32> {
        parse_numeric_value(
            &self.text,
            matches!(self.field, Field::Gamma(_)),
            self.min,
            self.max,
            self.step,
        )
    }
}

impl Panel {
    fn finish_edit(&mut self, commit: bool) {
        let Some(edit) = self.edit.take() else {
            return;
        };
        if !commit {
            return;
        }
        if let Some(value) = edit.value() {
            self.set_number(edit.field, value);
        }
    }
    fn number_value(&self, field: Field) -> Option<i32> {
        match field {
            Field::Tuning(i) => self.controls.get(i).map(|c| c.draft),
            Field::Video(i) => self.video.get(i).map(|c| c.draft),
            Field::Frame(i) => self.frames.get(i).map(|c| c.draft),
            _ => None,
        }
    }
    fn set_number(&mut self, field: Field, value: i32) {
        match field {
            Field::Tuning(i) => self.set_tuning_number(i, value),
            Field::Video(i) => {
                if let Some(c) = self.video.get_mut(i) {
                    c.draft = value;
                }
            }
            Field::Gamma(i) => self.set_gamma(i, value),
            Field::Custom(i) => self.custom_number(i, value),
            Field::Display(i) => self.set_display_draft(i, value),
            Field::Frame(i) => self.change_frame(i, value),
        }
    }
    pub(super) fn number(
        &self,
        field: Field,
        value: i32,
        min: i32,
        max: i32,
        step: i32,
        unit: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let compact = matches!(field, Field::Tuning(i) if self.is_fan_point(i));
        let has_slider = !matches!(field, Field::Custom(_)) && max > min;
        let width = match (field, unit) {
            (Field::Custom(_), "×10 kHz") => 130.,
            (Field::Custom(_), _) => 98.,
            _ => {
                let widest = [min, max, value]
                    .into_iter()
                    .map(|n| {
                        let reading = format!("{} {unit}", format_number(field, n));
                        self.control_text_width(reading.trim_end(), cx)
                    })
                    .fold(0., f32::max);
                let minimum_width = match field {
                    Field::Tuning(_) if self.page == 0 => 76.,
                    Field::Tuning(_) => 56.,
                    Field::Frame(_) => 64.,
                    Field::Display(_) | Field::Gamma(_) => 52.,
                    _ => 48.,
                };
                (((widest + 12.) / 4.).ceil() * 4.).max(minimum_width)
            }
        };
        let height = if has_slider { SLIDER_HEIGHT } else { 32. };
        let text = self.number_text(
            field,
            value,
            min,
            max,
            step,
            unit,
            size(px(width), px(height)),
            cx,
        );
        let input = h_flex().gap_2();
        if !has_slider {
            return input.child(text);
        }
        let input = if compact {
            input.w_full().min_w_0()
        } else {
            let rail = (width * 4.).min(240.);
            input.w(px(rail + 2. * THUMB_RADIUS + 8. + width))
        };
        let position = move |fraction: f32| {
            let range = i64::from(max) - i64::from(min);
            let step = i64::from(step.max(1));
            (i64::from(min)
                + ((fraction.clamp(0., 1.) as f64 * range as f64 / step as f64).round() as i64)
                    * step)
                .clamp(i64::from(min), i64::from(max)) as i32
        };
        let slot = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let geometry = slot.clone();
        let slider_bar = cx.theme().slider_bar;
        let slider_track = slider_bar.opacity(0.22);
        let slider_thumb = cx.theme().slider_thumb;
        let thumb_ring = slider_bar.opacity(0.65);
        let entity = cx.entity();
        let drag_entity = entity.clone();
        let slider_id = field_id(field);
        let pos_id = slider_id.clone();
        let core_id = slider_id.clone();
        let ptr_slot =
            std::rc::Rc::new(std::cell::RefCell::new(None::<Entity<SliderPointerState>>));
        let ptr_store = ptr_slot.clone();
        let down_ptr = ptr_slot.clone();
        let hover_ptr = ptr_slot.clone();
        let move_ptr = ptr_slot.clone();
        let up_ptr = ptr_slot;
        let ptr_id = ElementId::NamedChild(
            std::sync::Arc::new(ElementId::from(slider_id.clone())),
            "__sl-ptr".into(),
        );
        let track = canvas(
            move |_, window, cx| {
                let ptr = window
                    .use_keyed_state(ptr_id.clone(), cx, |_, _| SliderPointerState::default());
                *ptr_store.borrow_mut() = Some(ptr.clone());
                let s = *ptr.read(cx);
                let is_dragging = drag_entity.read(cx).slider == Some(field);
                let is_actively_dragging = is_dragging && s.dragged;
                let target_ratio =
                    ((value as f64 - min as f64) / (max as f64 - min as f64)).clamp(0., 1.) as f32;
                let ratio = smooth_value(
                    (pos_id.clone(), "sl-pos"),
                    target_ratio,
                    if is_actively_dragging {
                        Duration::ZERO
                    } else {
                        Duration::from_millis(190)
                    },
                    window,
                    cx,
                );
                let core_t = smooth_value(
                    (core_id.clone(), "sl-core"),
                    if s.hovered || is_dragging { 1. } else { 0. },
                    Duration::from_millis(160),
                    window,
                    cx,
                );
                (ratio, core_t)
            },
            move |bounds, (ratio, core_t), window, _| {
                geometry.set(Some(bounds));
                let inset = px(THUMB_RADIUS + 0.5 * core_t);
                let inner_inset = px((THUMB_RADIUS - 2.5) + 1.0 * core_t);
                let left = bounds.origin.x + px(THUMB_RADIUS);
                let width = (bounds.size.width - px(THUMB_RADIUS) * 2.).max(px(1.));
                let x = left + width * ratio;
                let y = bounds.origin.y + bounds.size.height * 0.5;
                let rail = |length, color| {
                    fill(
                        Bounds::new(point(left, y - px(3.)), size(length, px(6.))),
                        color,
                    )
                    .corner_radii(px(3.))
                };
                window.paint_quad(rail(width, slider_track));
                if x > left {
                    window.paint_quad(rail(x - left, slider_bar));
                }
                window.paint_quad(
                    fill(
                        Bounds::new(point(x - inset, y - inset), size(inset * 2., inset * 2.)),
                        thumb_ring,
                    )
                    .corner_radii(inset),
                );
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(x - inner_inset, y - inner_inset),
                            size(inner_inset * 2., inner_inset * 2.),
                        ),
                        slider_thumb,
                    )
                    .corner_radii(inner_inset),
                );
                let dragged = entity.clone();
                let move_state = move_ptr.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if !phase.bubble() || !ev.dragging() || dragged.read(cx).slider != Some(field) {
                        return;
                    }
                    if let Some(state) = move_state.borrow().as_ref() {
                        state.update(cx, |s, _| s.dragged = true);
                    }
                    let v = position(slider_fraction(bounds, ev.position.x));
                    dragged.update(cx, |p, cx| {
                        p.set_number(field, v);
                        cx.notify();
                    });
                });
                let up_state = up_ptr.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, _, _, cx| {
                    if ev.button == MouseButton::Left && entity.read(cx).slider == Some(field) {
                        if let Some(state) = up_state.borrow().as_ref() {
                            state.update(cx, |s, _| s.dragged = false);
                        }
                        entity.update(cx, |p, _| p.slider = None);
                    }
                });
            },
        )
        .size_full();

        let track_wrap = pointer_feedback(
            (slider_id, "slider-fb"),
            div()
                .id(("slider-track", slider_index(field)))
                .relative()
                .flex_1()
                .min_w(px(20.))
                .h(px(SLIDER_HEIGHT)),
            cx.theme().accent.opacity(0.55),
            cx.theme().accent,
            f32::from(cx.theme().radius),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |p, ev: &MouseDownEvent, _, cx| {
                if let Some(bounds) = slot.get() {
                    p.finish_edit(true);
                    if let Some(state) = down_ptr.borrow().as_ref() {
                        state.update(cx, |s, _| s.dragged = false);
                    }
                    p.slider = Some(field);
                    p.set_number(field, position(slider_fraction(bounds, ev.position.x)));
                    cx.notify();
                }
            }),
        )
        .child(track);

        let track_box = div()
            .id(("slider-box", slider_index(field)))
            .flex_1()
            .min_w(px(20.))
            .on_hover(move |hovered, window, cx| {
                if let Some(state) = hover_ptr.borrow().as_ref() {
                    state.update(cx, |s, _| s.hovered = *hovered);
                    window.refresh();
                }
            })
            .child(track_wrap);

        input.child(track_box).child(text)
    }

    #[allow(clippy::too_many_arguments)]
    fn number_text(
        &self,
        field: Field,
        value: i32,
        min: i32,
        max: i32,
        step: i32,
        unit: &'static str,
        input_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = field_id(field);
        let edit = self.edit.as_ref().filter(|e| e.field == field);
        let is_editing = edit.is_some();
        let radius = f32::from(cx.theme().radius);
        let focus_border = cx.theme().ring;
        let focus_id = id.clone();

        let mut base = h_flex()
            .id(id.clone())
            .relative()
            .w(input_size.width)
            .h(input_size.height)
            .px_1p5()
            .flex_shrink_0()
            .justify_center()
            .whitespace_nowrap()
            .overflow_hidden()
            .text_sm()
            .contour_fill(cx.theme().button, radius);
        if !is_editing {
            base = pointer_feedback(
                (id, "num-fb"),
                base,
                cx.theme().secondary_hover,
                cx.theme().secondary_active,
                radius,
            );
        }
        let base = base
            .ring_highlight(super::controls::control_highlight(cx), radius)
            .child(focus_ring_layer(
                (focus_id, "num-focus"),
                is_editing,
                focus_border,
                radius,
                Duration::from_millis(130),
            ));
        if let Some(edit) = edit {
            let (l, r) = (edit.anchor.min(edit.cursor), edit.anchor.max(edit.cursor));
            return base
                .track_focus(&edit.focus)
                .child(edit.text[..l].to_owned())
                .child(
                    div()
                        .bg(cx.theme().selection)
                        .child(edit.text[l..r].to_owned()),
                )
                .when(l == r, |d| {
                    d.child(div().w(px(1.)).h(px(17.)).bg(cx.theme().caret))
                })
                .child(edit.text[r..].to_owned())
                .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                    p.finish_edit(true);
                    cx.notify();
                }))
                .on_key_down(cx.listener(|p, e: &KeyDownEvent, _, cx| {
                    let Some(edit) = p.edit.as_mut() else {
                        return;
                    };
                    let k = &e.keystroke;
                    match k.key.as_str() {
                        "enter" => p.finish_edit(true),
                        "escape" => p.finish_edit(false),
                        "a" if k.modifiers.control => {
                            edit.anchor = 0;
                            edit.cursor = edit.text.len();
                        }
                        "v" if k.modifiers.control => {
                            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                                edit.replace(&text);
                            }
                        }
                        "backspace" | "delete" => {
                            if edit.anchor == edit.cursor {
                                edit.anchor = if k.key == "backspace" {
                                    edit.cursor.saturating_sub(1)
                                } else {
                                    (edit.cursor + 1).min(edit.text.len())
                                };
                            }
                            edit.replace("");
                        }
                        "left" | "right" | "home" | "end" => {
                            edit.cursor = match k.key.as_str() {
                                "left" => edit.cursor.saturating_sub(1),
                                "right" => (edit.cursor + 1).min(edit.text.len()),
                                "home" => 0,
                                _ => edit.text.len(),
                            };
                            if !k.modifiers.shift {
                                edit.anchor = edit.cursor;
                            }
                        }
                        _ => {
                            if k.modifiers.control {
                                return;
                            }
                            let text = k.key_char.as_deref().unwrap_or(&k.key);
                            if text.len() != 1 {
                                return;
                            }
                            edit.replace(text);
                        }
                    }
                    cx.stop_propagation();
                    cx.notify();
                }));
        }
        let formatted = format_number(field, value);
        base.cursor_text()
            .child(format!("{formatted} {unit}").trim_end().to_owned())
            .on_click(cx.listener(move |p, _, window, cx| {
                p.finish_edit(true);
                let focus = cx.focus_handle();
                let blur = cx.on_blur(&focus, window, move |p, _, cx| {
                    if p.edit.as_ref().is_some_and(|e| e.field == field) {
                        p.finish_edit(true);
                        cx.notify();
                    }
                });
                focus.focus(window, cx);
                let text = format_number(field, p.number_value(field).unwrap_or(value));
                let cursor = text.len();
                p.edit = Some(Edit {
                    field,
                    text,
                    cursor,
                    anchor: 0,
                    min,
                    max,
                    step,
                    focus,
                    _blur: blur,
                });
                cx.notify();
            }))
    }
}

fn field_id(field: Field) -> ElementId {
    match field {
        Field::Tuning(i) => ("tuning-number", i).into(),
        Field::Video(i) => ("video-number", i).into(),
        Field::Display(i) => ("display-number", i).into(),
        Field::Custom(i) => ("custom-number", i).into(),
        Field::Gamma(i) => ("gamma-number", i).into(),
        Field::Frame(i) => ("frame-number", i).into(),
    }
}

fn slider_index(field: Field) -> usize {
    match field {
        Field::Tuning(i) => i,
        Field::Video(i) => 1_000 + i,
        Field::Display(i) => 2_000 + i,
        Field::Custom(i) => 3_000 + i,
        Field::Gamma(i) => 4_000 + i,
        Field::Frame(i) => 5_000 + i,
    }
}

fn format_number(field: Field, value: i32) -> String {
    if matches!(field, Field::Gamma(_)) {
        format!("{:.2}", value as f64 / 100.)
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots(values: &[i32], min: i32, max: i32) -> Vec<SliderSlot> {
        values
            .iter()
            .map(|&value| SliderSlot { value, min, max })
            .collect()
    }

    fn values(slots: &[SliderSlot]) -> Vec<i32> {
        slots.iter().map(|s| s.value).collect()
    }

    #[test]
    fn group_validation_pushes_neighbors_and_clamps_fan_temperatures() {
        let mut s = slots(&[30, 45, 55, 70, 88], 20, 100);
        validate_group_sliders(&mut s, 1, 75, 5);
        assert_eq!(values(&s), [30, 75, 80, 85, 90]);

        validate_group_sliders(&mut s, 2, 95, 5);
        assert_eq!(values(&s), [30, 75, 90, 95, 100]);

        validate_group_sliders(&mut s, 4, 10, 5);
        assert_eq!(values(&s), [20, 25, 30, 35, 40]);
    }

    #[test]
    fn group_validation_handles_zero_offset_ranges_and_non_uniform_bounds() {
        let mut voltage = slots(&[900, 950, 1000], 700, 1200);
        validate_group_sliders(&mut voltage, 0, 1050, 0);
        assert_eq!(values(&voltage), [1050, 1050, 1050]);

        validate_group_sliders(&mut voltage, 2, 800, 0);
        assert_eq!(values(&voltage), [800, 800, 800]);

        let mut core = vec![
            SliderSlot {
                value: 1500,
                min: 500,
                max: 2200,
            },
            SliderSlot {
                value: 2500,
                min: 500,
                max: 3200,
            },
        ];
        validate_group_sliders(&mut core, 1, 1200, 0);
        assert_eq!(values(&core), [1200, 1200]);
    }

    #[test]
    fn group_validation_falls_back_gracefully_on_narrow_bounds() {
        let mut narrow = slots(&[10, 12, 14], 10, 14);
        validate_group_sliders(&mut narrow, 1, 13, 5);
        assert_eq!(values(&narrow), [10, 13, 14]);
    }

    #[test]
    fn parse_numeric_value_clamps_and_snaps_even_steps() {
        assert_eq!(
            parse_numeric_value("2519", false, 2000, 2700, 2),
            Some(2520)
        );
        assert_eq!(
            parse_numeric_value("3000", false, 2000, 2700, 2),
            Some(2700)
        );
        assert_eq!(parse_numeric_value("-5", false, -10, 15, 1), Some(-5));
        assert_eq!(parse_numeric_value("", false, 0, 100, 1), None);
        assert_eq!(parse_numeric_value("1.25", true, 50, 300, 1), Some(125));
    }
}
