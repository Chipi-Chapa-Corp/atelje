use atelje_core::{
    AiEditKind, AiModelChoice, ComputeBackend, DocScanMode, HotkeyPreset, PhotoDecision,
    SourceKind, ThemeMode, VramProfile, WindowControlsMode,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, ScrollDelta, ScrollEvent, SharedString, Window, WindowControlArea,
    div, img, px, relative,
};

use crate::app::{
    AteljeApp, CropHandle, CullMode, DarkroomTab, FaderKind, GalleryFilter, SelectionMode, ViewMode,
};
use crate::icons::icon;
use crate::theme::{self, Theme};

fn is_bipolar_fader(kind: FaderKind) -> bool {
    matches!(
        kind,
        FaderKind::Shadows | FaderKind::Highlights | FaderKind::Vibrance | FaderKind::Rotation
    )
}

fn theme_swatch_colors(mode: ThemeMode) -> (u32, u32) {
    match mode {
        ThemeMode::MonoChalk => (0x1B1B1E, 0xF3F3F5),
        ThemeMode::RoseSilk => (0x1D191B, 0xF0C2CF),
        ThemeMode::NordicSage => (0x171D1A, 0xA8DFBE),
        ThemeMode::StudioLight => (0xECEBE8, 0x202124),
        ThemeMode::DynamicDark => (0x1C1B19, 0xE8B86D),
    }
}

impl Render for AteljeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.view == ViewMode::Darkroom {
            self.tick_darkroom_fade(window, cx);
        }
        let t = self.theme;
        let viewport_w = f32::from(window.viewport_size().width).max(960.0);
        let viewport_h = f32::from(window.viewport_size().height).max(600.0);

        div()
            .id("atelje-root")
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.ai_prompt_focused {
                        this.ai_prompt_focused = false;
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_key_up(cx.listener(Self::handle_key_up))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if let Some(kind) = this.dragging_fader {
                    let track_origin_x = 32.0f32;
                    let track_w = 300.0f32;
                    let x = (f32::from(ev.position.x) - track_origin_x).clamp(0.0, track_w);
                    this.set_fader_normalized(kind, x / track_w, false, cx);
                } else if this.dragging_crop.is_some() {
                    this.update_crop_drag(f32::from(ev.position.x), f32::from(ev.position.y), cx);
                } else if this.selection_dragging {
                    let (ox, oy, dw, dh) = this.darkroom_stage_rect;
                    let u = (f32::from(ev.position.x) - ox) / dw.max(1.0);
                    let v = (f32::from(ev.position.y) - oy) / dh.max(1.0);
                    this.extend_selection_stroke(u, v, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.dragging_fader.is_some() {
                        this.finish_fader_drag(cx);
                    }
                    if this.selection_dragging {
                        this.finish_selection_stroke(cx);
                    }
                    if let Some(ov) = this.cull_overlay.as_mut()
                        && ov.show_challenger
                    {
                        ov.show_challenger = false;
                        cx.notify();
                    }
                    if this.dragging_crop.is_some() {
                        this.dragging_crop = None;
                        if let Some(folder) = &this.current_folder {
                            let _ = atelje_core::save_album_state(folder, &this.photos);
                        }
                        cx.notify();
                    }
                    if this.dragging_cull_pan || this.dragging_split || this.dragging_pan {
                        this.dragging_cull_pan = false;
                        this.dragging_split = false;
                        this.dragging_pan = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.dragging_pan || this.dragging_cull_pan {
                        this.dragging_pan = false;
                        this.dragging_cull_pan = false;
                        cx.notify();
                    }
                }),
            )
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .font_family(if cfg!(windows) {
                "Segoe UI"
            } else {
                "Adwaita Sans"
            })
            .text_size(px(17.))
            .bg(t.surface_dim())
            .text_color(t.on_surface())
            .child(self.render_header(t, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(match self.view {
                        ViewMode::Gallery => self
                            .render_gallery(t, viewport_w, viewport_h, cx)
                            .into_any_element(),
                        ViewMode::Cull => self
                            .render_cull(t, viewport_w, viewport_h, cx)
                            .into_any_element(),
                        ViewMode::Darkroom => self
                            .render_darkroom(t, viewport_w, viewport_h, cx)
                            .into_any_element(),
                    }),
            )
            .when(self.save_menu_open && self.view == ViewMode::Darkroom, |el| {
                el.child(self.render_save_dropdown(t, cx))
            })
            .when(self.source_menu_open, |el| {
                el.child(self.render_source_popover(t, cx))
            })
            .when(self.settings_open, |el| {
                el.child(self.render_settings_modal(t, cx))
            })
            .when_some(self.toast.clone(), |el, toast| {
                el.child(
                    div()
                        .absolute()
                        .bottom(px(22.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(22.))
                                .py(px(12.))
                                .rounded_full()
                                .bg(t.surface_highest())
                                .text_color(t.on_surface())
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .shadow(theme::floating_shadow())
                                .child(toast.message),
                        ),
                )
            })
    }
}

impl AteljeApp {
    fn render_header(
        &self,
        t: Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let show_wc = self.config.window_controls.should_show();

        div()
            .h(px(66.))
            .w_full()
            .px(px(16.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .bg(t.surface_dim())
            .child(self.render_header_left(t, cx))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Drag)
                    .when(self.view == ViewMode::Darkroom && !self.split_compare, |el| {
                        el.child(self.render_darkroom_mode_tabs(t, cx))
                    }),
            )
            .child(self.render_header_right(t, show_wc, cx))
    }

    fn render_header_left(&self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        match self.view {
            ViewMode::Gallery => {
                let src_icon = match self.source_kind {
                    SourceKind::PhoneAdb => "icons/phone.svg",
                    SourceKind::GooglePhotos => "icons/cloud.svg",
                    SourceKind::LocalFolder => "icons/folder.svg",
                };
                let issues_n = self.count_issues();
                let kept_n = self.count_kept();
                let can_go_up = self.source_kind == SourceKind::LocalFolder
                    && self.current_folder.as_ref().is_some_and(|cur| {
                        let pic = dirs::picture_dir()
                            .or_else(|| dirs::home_dir().map(|h| h.join("Pictures")));
                        if pic.as_ref() == Some(cur) || dirs::home_dir().as_ref() == Some(cur) {
                            return false;
                        }
                        cur.parent().is_some_and(|p| p.is_dir())
                    });

                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(can_go_up, |el| {
                        el.child(
                            div()
                                .id("folder-up-btn")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.navigate_up_folder(cx);
                                }))
                                .cursor_pointer()
                                .w(px(44.))
                                .h(px(44.))
                                .rounded_full()
                                .bg(t.surface_low())
                                .hover(|s| s.bg(t.surface_high()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("icons/arrow-up.svg", px(19.), t.on_surface())),
                        )
                    })
                    .child(
                        div()
                            .id("source-picker-btn")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.source_menu_open = !this.source_menu_open;
                                this.settings_open = false;
                                this.save_menu_open = false;
                                if this.source_menu_open {
                                    this.refresh_adb_devices();
                                    this.refresh_pictures_subfolders();
                                    if this.gphotos_client.is_none()
                                        && !this.gphotos_connecting
                                        && this.gphotos_error.is_none()
                                    {
                                        this.connect_google_photos(cx);
                                    }
                                }
                                cx.notify();
                            }))
                            .cursor_pointer()
                            .h(px(46.))
                            .px(px(18.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .hover(|s| s.bg(t.surface_highest()))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(icon(src_icon, px(20.), t.on_surface()))
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_surface())
                                    .child(self.album_name.clone()),
                            )
                            .child(icon(
                                "icons/chevron-down.svg",
                                px(17.),
                                t.on_surface_variant(),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(self.filter_seg(
                                t,
                                GalleryFilter::All,
                                "All".into(),
                                true,
                                false,
                                cx,
                            ))
                            .child(self.filter_seg(
                                t,
                                GalleryFilter::Stacks,
                                "Stacks".into(),
                                false,
                                false,
                                cx,
                            ))
                            .child(self.filter_seg(
                                t,
                                GalleryFilter::Issues,
                                format!("✦ {issues_n}"),
                                false,
                                false,
                                cx,
                            ))
                            .child(self.filter_seg(
                                t,
                                GalleryFilter::Kept,
                                format!("✓ {kept_n}"),
                                false,
                                true,
                                cx,
                            )),
                    )
                    .into_any_element()
            }
            ViewMode::Cull => {
                let burst_count = self.stacks.iter().filter(|s| s.is_burst()).count().max(1);
                let burst_pos = self
                    .stacks
                    .iter()
                    .take(self.active_stack_idx + 1)
                    .filter(|s| s.is_burst())
                    .count()
                    .max(1);
                let stack_len = self
                    .stacks
                    .get(self.active_stack_idx)
                    .map(|s| s.len())
                    .unwrap_or(0);

                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(self.back_pill(t, self.album_name.clone(), ViewMode::Gallery, cx))
                    .child(
                        div()
                            .h(px(44.))
                            .px(px(16.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("icons/layers.svg", px(18.), t.on_surface_variant()))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_surface())
                                    .child(format!("Burst {burst_pos} / {burst_count}")),
                            ),
                    )
                    .child({
                        let two_on =
                            self.cull_mode == CullMode::SideBySide && self.cull_pane_count == 2;
                        let three_on =
                            self.cull_mode == CullMode::SideBySide && self.cull_pane_count >= 3;
                        let overlay_on = self.cull_mode == CullMode::Overlay;
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .child(
                                div()
                                    .id("cull-2up-btn")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_cull_pane_count(2, cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(44.))
                                    .px(px(16.))
                                    .rounded_l(px(22.))
                                    .rounded_r(px(9.))
                                    .bg(if two_on {
                                        t.primary_container()
                                    } else {
                                        t.surface_low()
                                    })
                                    .hover(|s| if two_on { s } else { s.bg(t.surface_high()) })
                                    .text_color(if two_on {
                                        t.on_primary_container()
                                    } else {
                                        t.on_surface_variant()
                                    })
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .flex()
                                    .items_center()
                                    .child("2-up"),
                            )
                            .when(stack_len >= 3, |row| {
                                row.child(
                                    div()
                                        .id("cull-3up-btn")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.set_cull_pane_count(3, cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(44.))
                                        .px(px(16.))
                                        .rounded(px(9.))
                                        .bg(if three_on {
                                            t.primary_container()
                                        } else {
                                            t.surface_low()
                                        })
                                        .hover(|s| {
                                            if three_on {
                                                s
                                            } else {
                                                s.bg(t.surface_high())
                                            }
                                        })
                                        .text_color(if three_on {
                                            t.on_primary_container()
                                        } else {
                                            t.on_surface_variant()
                                        })
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .flex()
                                        .items_center()
                                        .child("3-up"),
                                )
                            })
                            .child(
                                div()
                                    .id("cull-overlay-btn")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_cull_overlay_mode(cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(44.))
                                    .px(px(16.))
                                    .rounded_l(px(9.))
                                    .rounded_r(px(22.))
                                    .bg(if overlay_on {
                                        t.primary_container()
                                    } else {
                                        t.surface_low()
                                    })
                                    .hover(|s| if overlay_on { s } else { s.bg(t.surface_high()) })
                                    .text_color(if overlay_on {
                                        t.on_primary_container()
                                    } else {
                                        t.on_surface_variant()
                                    })
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icon(
                                        "icons/blend.svg",
                                        px(16.),
                                        if overlay_on {
                                            t.on_primary_container()
                                        } else {
                                            t.on_surface_variant()
                                        },
                                    ))
                                    .child("Overlay"),
                            )
                    })
                    .into_any_element()
            }
            ViewMode::Darkroom => {
                let busy = self.is_ai_busy();
                let can_undo = !self.undo_stack.is_empty() && !busy;
                let can_redo = !self.redo_stack.is_empty() && !busy;
                let has_edits = self.darkroom_photo_idx.is_some_and(|idx| {
                    !self.photos[idx].recipe.is_identity()
                        || self.photos[idx].recipe.active_mask.is_some()
                });
                let back_label = if self.darkroom_return_view == ViewMode::Cull {
                    "Burst"
                } else {
                    "Gallery"
                };

                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(self.back_pill(t, back_label.into(), self.darkroom_return_view, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id("darkroom-undo-btn")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.is_ai_busy() {
                                            this.undo(cx);
                                        }
                                    }))
                                    .when(can_undo, |s| s.cursor_pointer().hover(|h| h.bg(t.surface_high())))
                                    .h(px(44.))
                                    .px(px(16.))
                                    .rounded_l_full()
                                    .rounded_r(px(8.))
                                    .bg(t.surface_low())
                                    .opacity(if can_undo { 1.0 } else { 0.4 })
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(icon("icons/undo.svg", px(18.), t.on_surface()))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.on_surface())
                                            .child("Undo"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("darkroom-redo-btn")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.is_ai_busy() {
                                            this.redo(cx);
                                        }
                                    }))
                                    .when(can_redo, |s| s.cursor_pointer().hover(|h| h.bg(t.surface_high())))
                                    .h(px(44.))
                                    .w(px(44.))
                                    .rounded_l(px(8.))
                                    .rounded_r_full()
                                    .bg(t.surface_low())
                                    .opacity(if can_redo { 1.0 } else { 0.4 })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/redo.svg", px(18.), t.on_surface())),
                            ),
                    )
                    .when(has_edits, |el| {
                        el.child(
                            div()
                                .id("darkroom-reset-all")
                                .on_click(cx.listener(|this, _, _, cx| this.reset_all_edits(cx)))
                                .when(!busy, |s| s.cursor_pointer().hover(|h| h.bg(t.surface_high())))
                                .opacity(if busy { 0.4 } else { 1.0 })
                                .h(px(44.))
                                .px(px(16.))
                                .rounded_full()
                                .bg(t.surface_low())
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(icon("icons/reset.svg", px(17.), t.on_surface_variant()))
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.on_surface_variant())
                                        .child("Reset"),
                                ),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn render_darkroom_mode_tabs(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = [
            (DarkroomTab::Tone, "icons/sun.svg", "tab-tone"),
            (DarkroomTab::ColorPick, "icons/pipette.svg", "tab-color"),
            (DarkroomTab::DoubleExposure, "icons/blend.svg", "tab-double"),
            (DarkroomTab::CropDoc, "icons/crop.svg", "tab-crop"),
        ];
        div()
            .flex()
            .items_center()
            .gap(px(3.))
            .children(tabs.into_iter().enumerate().map(|(i, (tab, svg_path, id))| {
                let active = self.darkroom_tab == tab;
                let mut btn = div()
                    .id(id)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_darkroom_tab(tab, cx);
                    }))
                    .cursor_pointer()
                    .w(px(58.))
                    .h(px(46.))
                    .flex()
                    .items_center()
                    .justify_center();

                btn = if active {
                    btn.rounded_full().bg(t.primary())
                } else {
                    let b = btn.bg(t.surface_low()).hover(|s| s.bg(t.surface_high()));
                    if i == 0 {
                        b.rounded_l(px(23.)).rounded_r(px(10.))
                    } else if i == 3 {
                        b.rounded_l(px(10.)).rounded_r(px(23.))
                    } else {
                        b.rounded(px(10.))
                    }
                };

                btn.child(icon(
                    svg_path,
                    px(21.),
                    if active {
                        t.on_primary()
                    } else {
                        t.on_surface_variant()
                    },
                ))
            }))
    }

    fn render_header_right(
        &self,
        t: Theme,
        show_wc: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dropped_n = self.count_dropped();

        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(self.view == ViewMode::Gallery && dropped_n > 0, |el| {
                el.child(
                    div()
                        .id("apply-cull-btn")
                        .on_click(cx.listener(|this, _, _, cx| this.apply_cull_moves(cx)))
                        .cursor_pointer()
                        .h(px(44.))
                        .px(px(18.))
                        .rounded_full()
                        .bg(t.error_container())
                        .hover(|s| s.opacity(0.92))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("icons/trash.svg", px(18.), t.on_error_container()))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.on_error_container())
                                .child(format!("Trim {dropped_n}")),
                        ),
                )
            })
            .when(self.view == ViewMode::Cull, |el| {
                let quick = if self.cull_mode == CullMode::SideBySide {
                    self.cull_quick_action()
                } else {
                    None
                };
                el.when_some(quick, |row, (quick_label, _)| {
                    row.child(
                        div()
                            .id("cull-keep-best-only")
                            .on_click(cx.listener(|this, _, _, cx| this.run_cull_quick_action(cx)))
                            .cursor_pointer()
                            .h(px(44.))
                            .px(px(18.))
                            .rounded_full()
                            .bg(t.tertiary_container())
                            .hover(|s| s.opacity(0.92))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("icons/check.svg", px(18.), t.on_tertiary_container()))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_tertiary_container())
                                    .child(quick_label),
                            ),
                    )
                })
                .child(
                    div()
                        .id("cull-next-burst")
                        .on_click(cx.listener(|this, _, _, cx| this.step_cull_stack(1, cx)))
                        .cursor_pointer()
                        .h(px(44.))
                        .px(px(18.))
                        .rounded_full()
                        .bg(t.primary())
                        .hover(|s| s.opacity(0.92))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.on_primary())
                                .child("Next"),
                        )
                        .child(icon("icons/arrow-right.svg", px(17.), t.on_primary())),
                )
            })
            .when(self.view == ViewMode::Darkroom, |el| {
                let busy = self.is_ai_busy();
                el.child(
                    div()
                        .id("split-toggle-btn")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.is_ai_busy() {
                                this.split_compare = !this.split_compare;
                                cx.notify();
                            }
                        }))
                        .when(!busy, |s| s.cursor_pointer().hover(|h| h.bg(t.surface_high())))
                        .opacity(if busy { 0.4 } else { 1.0 })
                        .w(px(44.))
                        .h(px(44.))
                        .rounded_full()
                        .bg(if self.split_compare {
                            t.primary_container()
                        } else {
                            t.surface_low()
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(
                            "icons/split.svg",
                            px(19.),
                            if self.split_compare {
                                t.on_primary_container()
                            } else {
                                t.on_surface_variant()
                            },
                        )),
                )
                .child({
                    // M3E Split Save Button: calm tonal when clean, bold Filled Primary when unsaved changes exist!
                    let dirty = self
                        .darkroom_photo_idx
                        .is_some_and(|idx| self.has_unsaved_changes(idx));
                    let save_bg = if dirty { t.primary() } else { t.surface_high() };
                    let save_fg = if dirty { t.on_primary() } else { t.on_surface_variant() };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .opacity(if busy { 0.4 } else { 1.0 })
                        .child(
                            div()
                                .id("save-photo-btn")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.is_ai_busy() {
                                        this.save_darkroom_photo(false, cx);
                                    }
                                }))
                                .when(!busy, |s| s.cursor_pointer().hover(|h| h.opacity(0.92)))
                                .h(px(44.))
                                .px(px(18.))
                                .rounded_l_full()
                                .rounded_r(px(6.))
                                .bg(save_bg)
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(icon("icons/save.svg", px(18.), save_fg))
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(save_fg)
                                        .child(if self.save_busy { "Saving…" } else { "Save" }),
                                ),
                        )
                        .child(
                            div()
                                .id("save-menu-btn")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.is_ai_busy() {
                                        this.save_menu_open = !this.save_menu_open;
                                        this.settings_open = false;
                                        this.source_menu_open = false;
                                        cx.notify();
                                    }
                                }))
                                .when(!busy, |s| s.cursor_pointer().hover(|h| h.opacity(0.92)))
                                .h(px(44.))
                                .w(px(38.))
                                .rounded_l(px(6.))
                                .rounded_r_full()
                                .bg(save_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("icons/chevron-down.svg", px(16.), save_fg)),
                        )
                })
            })
            .child(
                div()
                    .id("settings-btn")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_open = !this.settings_open;
                        this.source_menu_open = false;
                        this.save_menu_open = false;
                        cx.notify();
                    }))
                    .cursor_pointer()
                    .w(px(44.))
                    .h(px(44.))
                    .rounded_full()
                    .bg(if self.settings_open {
                        t.primary_container()
                    } else {
                        t.surface_low()
                    })
                    .hover(|s| s.bg(t.surface_high()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        "icons/settings.svg",
                        px(20.),
                        if self.settings_open {
                            t.on_primary_container()
                        } else {
                            t.on_surface_variant()
                        },
                    )),
            )
            .when(show_wc, |el| {
                el.child(div().w(px(1.)).h(px(20.)).mx(px(2.)).bg(t.surface_high()))
                    .child(
                        div()
                            .id("wc-min")
                            .window_control_area(WindowControlArea::Min)
                            .on_click(|_, window, _| window.minimize_window())
                            .cursor_pointer()
                            .w(px(32.))
                            .h(px(32.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/win-min.svg", px(13.), t.on_surface_variant())),
                    )
                    .child(
                        div()
                            .id("wc-max")
                            .window_control_area(WindowControlArea::Max)
                            .on_click(|_, window, _| window.zoom_window())
                            .cursor_pointer()
                            .w(px(32.))
                            .h(px(32.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/win-max.svg", px(12.), t.on_surface_variant())),
                    )
                    .child(
                        div()
                            .id("wc-close")
                            .window_control_area(WindowControlArea::Close)
                            .on_click(|_, window, _| window.remove_window())
                            .cursor_pointer()
                            .w(px(32.))
                            .h(px(32.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .hover(|s| s.bg(t.error_container()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/win-close.svg", px(13.), t.on_surface())),
                    )
            })
    }

    fn back_pill(
        &self,
        t: Theme,
        label: String,
        target: ViewMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("back-nav-pill")
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.ai_busy.is_some() || this.erase_busy {
                    this.cancel_active_ai(cx);
                }
                this.view = target;
                this.split_compare = false;
                this.save_menu_open = false;
                cx.notify();
            }))
            .cursor_pointer()
            .h(px(46.))
            .px(px(18.))
            .rounded_full()
            .bg(t.surface_high())
            .hover(|s| s.bg(t.surface_highest()))
            .flex()
            .items_center()
            .gap(px(9.))
            .child(icon("icons/arrow-left.svg", px(18.), t.on_surface()))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.on_surface())
                    .child(label),
            )
    }

    // Identical horizontal padding in selected & unselected states: ZERO width jump!
    fn filter_seg(
        &self,
        t: Theme,
        filter: GalleryFilter,
        label: String,
        is_first: bool,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.filter == filter;
        let mut el = div()
            .id(SharedString::from(format!("flt-{filter:?}")))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.filter = filter;
                cx.notify();
            }))
            .cursor_pointer()
            .h(px(46.))
            .px(px(18.))
            .flex()
            .items_center()
            .text_size(px(16.))
            .font_weight(FontWeight::SEMIBOLD);

        el = if selected {
            el.rounded_full()
                .bg(t.primary_container())
                .text_color(t.on_primary_container())
        } else {
            let e = el
                .bg(t.surface_low())
                .hover(|s| s.bg(t.surface_high()))
                .text_color(t.on_surface_variant());
            if is_first {
                e.rounded_l(px(23.)).rounded_r(px(10.))
            } else if is_last {
                e.rounded_l(px(10.)).rounded_r(px(23.))
            } else {
                e.rounded(px(10.))
            }
        };

        el.child(label)
    }

    // === SLEEK COMPACT M3E HORIZONTAL FOLDER / ALBUM CARD (ALL 4 CORNERS ROUNDED, ZERO BLEED) ===
    #[allow(clippy::too_many_arguments)]
    fn render_folder_card(
        &self,
        t: Theme,
        id: SharedString,
        icon_path: &'static str,
        title: String,
        count: String,
        cover: Option<std::sync::Arc<gpui::RenderImage>>,
        active: bool,
        on_click: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut thumb_box = div()
            .w(px(52.))
            .h(px(52.))
            .flex_shrink_0()
            .rounded(px(14.))
            .bg(if active {
                theme::hex_alpha(0x000000, 0x22)
            } else {
                t.surface_high()
            })
            .flex()
            .items_center()
            .justify_center();

        if let Some(im) = cover {
            thumb_box = thumb_box.child(
                img(im)
                    .size_full()
                    .rounded(px(14.))
                    .object_fit(ObjectFit::Cover),
            );
        } else {
            thumb_box = thumb_box.child(icon(
                icon_path,
                px(22.),
                if active {
                    t.on_primary_container()
                } else {
                    t.on_surface_variant()
                },
            ));
        }

        div()
            .id(id)
            .on_click(cx.listener(on_click))
            .cursor_pointer()
            .flex_1()
            .min_w_0()
            .h(px(68.))
            .p(px(8.))
            .pr(px(14.))
            .rounded(px(20.))
            .bg(if active {
                t.primary_container()
            } else {
                t.surface_container()
            })
            .hover(|s| {
                if active {
                    s
                } else {
                    s.bg(t.surface_high())
                }
            })
            .flex()
            .items_center()
            .gap(px(12.))
            .child(thumb_box)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if active {
                                t.on_primary_container()
                            } else {
                                t.on_surface()
                            })
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(icon(
                                icon_path,
                                px(13.),
                                if active {
                                    t.on_primary_container()
                                } else {
                                    t.on_surface_variant()
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if active {
                                        t.on_primary_container()
                                    } else {
                                        t.on_surface_variant()
                                    })
                                    .child(count),
                            ),
                    ),
            )
            .into_any_element()
    }

    // === SCREEN 1: VIRTUALIZED JUSTIFIED STACKED GALLERY + SMOOTH SCROLL ===
    fn render_gallery(
        &mut self,
        t: Theme,
        viewport_w: f32,
        viewport_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.loading_library {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(icon("icons/sparkles.svg", px(32.), t.primary()))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.on_surface())
                        .child(self.loading_status.clone()),
                )
                .into_any_element();
        }

        let visible_stacks = self.filtered_stack_indices();
        let has_subfolders =
            self.source_kind == SourceKind::LocalFolder && !self.subfolders.is_empty();
        if visible_stacks.is_empty() && !has_subfolders {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.))
                .child(icon("icons/folder.svg", px(42.), t.primary()))
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.on_surface())
                        .child(if self.photos.is_empty() {
                            "Open a photo folder or connect Google Photos"
                        } else {
                            "No photos match this filter"
                        }),
                )
                .child(
                    div()
                        .id("empty-open-folder")
                        .on_click(cx.listener(|this, _, _, cx| this.pick_local_folder(cx)))
                        .cursor_pointer()
                        .h(px(44.))
                        .px(px(24.))
                        .rounded_full()
                        .bg(t.primary())
                        .text_color(t.on_primary())
                        .text_size(px(15.))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("icons/folder.svg", px(18.), t.on_primary()))
                        .child("Open Folder"),
                )
                .into_any_element();
        }

        // Compute natural-aspect justified rows dynamically for current window width
        struct GalleryRow {
            y: f32,
            height: f32,
            tiles: Vec<(usize, f32)>,
        }
        let usable_w = (viewport_w - 28.0).max(600.0);
        let target_row_h = 238.0f32;
        let gap = 9.0f32;
        let mut rows: Vec<GalleryRow> = Vec::new();
        let mut cur_row: Vec<(usize, f32)> = Vec::new();
        let mut aspect_sum = 0.0f32;
        let mut cur_y = 0.0f32;

        for &s_idx in &visible_stacks {
            let stack = &self.stacks[s_idx];
            let aspect = self.photos[stack.best_idx].aspect;
            cur_row.push((s_idx, aspect));
            aspect_sum += aspect;

            let total_gaps = gap * (cur_row.len().saturating_sub(1) as f32);
            let row_h = (usable_w - total_gaps) / aspect_sum.max(0.5);
            if row_h <= target_row_h && cur_row.len() >= 3 {
                let h = row_h.clamp(168.0, 275.0);
                rows.push(GalleryRow {
                    y: cur_y,
                    height: h,
                    tiles: std::mem::take(&mut cur_row),
                });
                cur_y += h + gap;
                aspect_sum = 0.0;
            }
        }
        if !cur_row.is_empty() {
            let total_gaps = gap * (cur_row.len().saturating_sub(1) as f32);
            let h = ((usable_w - total_gaps) / aspect_sum.max(1.0)).clamp(178.0, 245.0);
            rows.push(GalleryRow {
                y: cur_y,
                height: h,
                tiles: cur_row,
            });
            cur_y += h + gap;
        }

        let subfolders = if has_subfolders {
            self.subfolders.clone()
        } else {
            Vec::new()
        };
        let sub_cols = ((usable_w / 248.0).floor() as usize).clamp(3, 6);
        let sub_row_count = subfolders.len().div_ceil(sub_cols);
        let subfolders_h = if sub_row_count > 0 {
            sub_row_count as f32 * (68.0 + 10.0) + 10.0
        } else {
            0.0
        };

        let scroll_viewport_h = (viewport_h - 66.0).max(200.0);
        let total_content_h = subfolders_h + cur_y + 24.0;
        self.gallery_max_scroll = (total_content_h - scroll_viewport_h).max(0.0) as f64;

        // Viewport virtualization: only mount visible rows + overscan buffer
        let scroll_y = (-f32::from(self.gallery_scroll.offset().y)).max(0.0);
        let overscan = 540.0f32;
        let vis_top = (scroll_y - subfolders_h - overscan).max(0.0);
        let vis_bot = (scroll_y - subfolders_h) + scroll_viewport_h + overscan;

        let mut top_spacer_h = 0.0f32;
        let mut bot_spacer_h = 0.0f32;
        let mut mounted_rows = Vec::new();
        let mut visible_photo_ids = Vec::new();

        for (r_idx, row) in rows.into_iter().enumerate() {
            if row.y + row.height < vis_top {
                top_spacer_h += row.height + gap;
            } else if row.y > vis_bot {
                bot_spacer_h += row.height + gap;
            } else {
                for &(s_idx, _) in &row.tiles {
                    visible_photo_ids.push(self.stacks[s_idx].best_idx);
                }
                mounted_rows.push((r_idx, row.height, row.tiles));
            }
        }
        self.ensure_visible_thumbs_loaded(&visible_photo_ids);

        let streaming = self.stream_total > 0 && self.stream_loaded < self.stream_total;
        let stream_frac = if self.stream_total > 0 {
            (self.stream_loaded as f32 / self.stream_total as f32).clamp(0.02, 1.0)
        } else {
            0.0
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .when(streaming, |el| {
                el.child(
                    div()
                        .px(px(16.))
                        .pb(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .h(px(5.))
                                .rounded_full()
                                .bg(t.surface_high())
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(stream_frac))
                                        .rounded_full()
                                        .bg(t.primary()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.on_surface_variant())
                                .child(format!(
                                    "Grouping bursts {} / {}",
                                    self.stream_loaded, self.stream_total
                                )),
                        ),
                )
            })
            .child(
                div()
                    .id("gallery-scroll")
                    .track_scroll(&self.gallery_scroll)
                    .on_scroll(cx.listener(Self::handle_gallery_scroll))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(14.))
                    .pb(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(gap))
                    .when(!subfolders.is_empty(), |el| {
                        let sub_rows: Vec<Vec<(usize, atelje_core::SubfolderEntry)>> = subfolders
                            .into_iter()
                            .enumerate()
                            .collect::<Vec<_>>()
                            .chunks(sub_cols)
                            .map(|c| c.to_vec())
                            .collect();
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(10.))
                                .pb(px(10.))
                                .children(sub_rows.into_iter().enumerate().map(|(r, chunk)| {
                                    let missing = sub_cols.saturating_sub(chunk.len());
                                    div()
                                        .id(SharedString::from(format!("sub-row-{r}")))
                                        .flex()
                                        .gap(px(10.))
                                        .w_full()
                                        .children(chunk.into_iter().map(|(i, sub)| {
                                            let cover =
                                                self.subfolder_covers.get(&sub.path).cloned();
                                            let path = sub.path.clone();
                                            self.render_folder_card(
                                                t,
                                                SharedString::from(format!("sub-{i}")),
                                                "icons/folder.svg",
                                                sub.name,
                                                sub.photo_count.to_string(),
                                                cover,
                                                false,
                                                move |this, _, _, cx| {
                                                    this.load_folder(
                                                        path.clone(),
                                                        SourceKind::LocalFolder,
                                                        cx,
                                                    );
                                                },
                                                cx,
                                            )
                                        }))
                                        .children((0..missing).map(|_| div().flex_1().min_w_0()))
                                })),
                        )
                    })
                    .when(top_spacer_h > 0.0, |el| {
                        el.child(div().w_full().h(px(top_spacer_h.max(0.0))).flex_shrink_0())
                    })
                    .children(mounted_rows.into_iter().map(|(r_idx, row_h, tiles)| {
                        div()
                            .id(SharedString::from(format!("row-{r_idx}")))
                            .flex()
                            .flex_shrink_0()
                            .gap(px(gap))
                            .h(px(row_h))
                            .w_full()
                            .children(tiles.into_iter().map(|(s_idx, aspect)| {
                                let stack = &self.stacks[s_idx];
                                let skim_pos = self.skim_frame.get(&s_idx).copied().unwrap_or(0);
                                let shown_idx = stack
                                    .photo_indices
                                    .get(skim_pos)
                                    .copied()
                                    .unwrap_or(stack.best_idx);
                                let is_hovered = self.hovered_stack == Some(s_idx);
                                let has_issues = stack
                                    .photo_indices
                                    .iter()
                                    .any(|&i| !self.photos[i].issues.is_empty());
                                let is_kept = stack
                                    .photo_indices
                                    .iter()
                                    .any(|&i| self.photos[i].decision == PhotoDecision::Kept);
                                let all_dropped = stack
                                    .photo_indices
                                    .iter()
                                    .all(|&i| self.photos[i].decision == PhotoDecision::Dropped);
                                let tile_w = row_h * aspect;
                                let thumb = self
                                    .thumbs
                                    .get(&shown_idx)
                                    .or_else(|| self.thumbs.get(&stack.best_idx))
                                    .cloned();
                                let stack_len = stack.len();

                                let mut card = div()
                                    .id(SharedString::from(format!("tile-{s_idx}")))
                                    .relative()
                                    .w(px(tile_w))
                                    .h(px(row_h))
                                    .rounded(px(18.))
                                    .overflow_hidden()
                                    .bg(if thumb.is_some() {
                                        t.surface_container()
                                    } else {
                                        t.surface_high()
                                    })
                                    .cursor_pointer()
                                    .when(all_dropped, |el| el.opacity(0.32))
                                    // Pure hover tracking (no 2016 e-shop cursor skimming!)
                                    .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                                        if this.hovered_stack != Some(s_idx) {
                                            this.hovered_stack = Some(s_idx);
                                            if stack_len > 1 {
                                                this.ensure_stack_thumbs_loaded(s_idx);
                                            }
                                            cx.notify();
                                        }
                                    }))
                                    // Horizontal scroll OR Shift+scroll steps through burst frames
                                    .when(stack_len > 1, |el| {
                                        el.on_scroll(cx.listener(
                                            move |this, ev: &ScrollEvent, _, cx| {
                                                let (dx, dy) = match ev.delta {
                                                    ScrollDelta::Lines(p) => (p.x, p.y),
                                                    ScrollDelta::Pixels(p) => {
                                                        (f32::from(p.x) / 36.0, f32::from(p.y) / 36.0)
                                                    }
                                                };
                                                if dx.abs() > 0.08 {
                                                    cx.stop_propagation();
                                                    let step = if dx < 0.0 { 1 } else { -1 };
                                                    this.skim_stack_by(s_idx, step, cx);
                                                } else if ev.modifiers.shift && dy.abs() > 0.08 {
                                                    cx.stop_propagation();
                                                    let step = if dy < 0.0 { 1 } else { -1 };
                                                    this.skim_stack_by(s_idx, step, cx);
                                                }
                                            },
                                        ))
                                    })
                                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                        if ev.click_count() >= 2 || stack_len == 1 {
                                            this.open_darkroom(shown_idx, cx);
                                        } else {
                                            this.open_cull_at_stack(s_idx, cx);
                                        }
                                    }));

                                if let Some(render_img) = thumb {
                                    card = card.child(
                                        img(render_img)
                                            .size_full()
                                            .rounded(px(18.))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                } else {
                                    card = card.child(
                                        div()
                                            .size_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .w(px(36.))
                                                    .h(px(36.))
                                                    .rounded_full()
                                                    .bg(t.surface_highest()),
                                            ),
                                    );
                                }

                                if has_issues {
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .top(px(10.))
                                            .left(px(10.))
                                            .w(px(34.))
                                            .h(px(34.))
                                            .rounded(px(12.))
                                            .bg(t.overlay_dark())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/sparkles.svg",
                                                px(17.),
                                                theme::hex(0xE8B86D),
                                            )),
                                    );
                                }

                                if stack_len > 1 {
                                    let skimmed = skim_pos > 0;
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .top(px(10.))
                                            .right(px(10.))
                                            .h(px(34.))
                                            .px(px(11.))
                                            .rounded(px(12.))
                                            .bg(if skimmed {
                                                t.primary()
                                            } else {
                                                t.overlay_dark()
                                            })
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(icon(
                                                "icons/layers.svg",
                                                px(16.),
                                                if skimmed {
                                                    t.on_primary()
                                                } else {
                                                    t.on_surface()
                                                },
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(if skimmed {
                                                        t.on_primary()
                                                    } else {
                                                        t.on_surface()
                                                    })
                                                    .child(if skimmed || is_hovered {
                                                        format!("{}/{stack_len}", skim_pos + 1)
                                                    } else {
                                                        format!("{stack_len}")
                                                    }),
                                            ),
                                    );
                                }

                                if is_kept {
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .bottom(px(10.))
                                            .right(px(10.))
                                            .w(px(34.))
                                            .h(px(34.))
                                            .rounded(px(12.))
                                            .bg(t.tertiary())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/check.svg",
                                                px(18.),
                                                t.on_tertiary(),
                                            )),
                                    );
                                }

                                if (is_hovered || skim_pos > 0) && stack_len > 1 {
                                    let dot_count = stack_len.min(9);
                                    let active_dot = (skim_pos * dot_count) / stack_len;
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .bottom(px(10.))
                                            .left_0()
                                            .right_0()
                                            .flex()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .px(px(9.))
                                                    .py(px(5.))
                                                    .rounded_full()
                                                    .bg(t.overlay_dark())
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.))
                                                    .children((0..dot_count).map(|d| {
                                                        let on = d == active_dot;
                                                        div()
                                                            .h(px(5.))
                                                            .w(px(if on { 15. } else { 5. }))
                                                            .rounded_full()
                                                            .bg(if on {
                                                                t.primary()
                                                            } else {
                                                                theme::hex_alpha(0xEFE9DF, 0x55)
                                                            })
                                                    })),
                                            ),
                                    );
                                }

                                card
                            }))
                    }))
                    .when(bot_spacer_h > 0.0, |el| {
                        el.child(div().w_full().h(px(bot_spacer_h.max(0.0))).flex_shrink_0())
                    }),
            )
            .into_any_element()
    }

    // === SCREEN 2: EQUAL-SIZE SYNCHRONIZED BURST COMPARE (2-UP / 3-UP / OVERLAY) ===
    fn render_cull(
        &self,
        t: Theme,
        viewport_w: f32,
        viewport_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.cull_mode == CullMode::Overlay {
            return self
                .render_cull_overlay(t, viewport_w, viewport_h, cx)
                .into_any_element();
        }
        let Some(stack) = self.stacks.get(self.active_stack_idx) else {
            return div().size_full().into_any_element();
        };
        let slots = if self.cull_slots.is_empty() {
            stack.photo_indices.iter().take(2).copied().collect::<Vec<_>>()
        } else {
            self.cull_slots.clone()
        };
        let pane_count = slots.len().max(1);
        let strip_h = 80.0f32;
        let pane_gap = 10.0f32;
        let stage_w = (viewport_w - 28.0 - pane_gap * (pane_count.saturating_sub(1) as f32))
            / pane_count as f32;
        let stage_h = (viewport_h - 66.0 - strip_h - 24.0).max(260.0);
        let zoom = self.cull_zoom.clamp(1.0, 6.0);
        let pane_radius = if zoom > 1.01 { 8. } else { 20. };

        div()
            .size_full()
            .px(px(14.))
            .pb(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                // Equal-size synchronized photo panes
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .gap(px(pane_gap))
                    .children(slots.iter().enumerate().map(|(slot_idx, &photo_idx)| {
                        let photo = &self.photos[photo_idx];
                        let is_best = photo_idx == stack.best_idx;
                        let is_focused = slot_idx == self.cull_focused_slot;
                        let frame_rank = stack
                            .photo_indices
                            .iter()
                            .position(|&i| i == photo_idx)
                            .map(|p| p + 1)
                            .unwrap_or(slot_idx + 1);
                        let is_kept = photo.decision == PhotoDecision::Kept;
                        let is_dropped = photo.decision == PhotoDecision::Dropped;
                        let hires_ready = self.cull_full_imgs.contains_key(&photo_idx);
                        let img_arc = self
                            .cull_full_imgs
                            .get(&photo_idx)
                            .or_else(|| self.thumbs.get(&photo_idx))
                            .cloned();

                        let aspect = photo.aspect.clamp(0.25, 4.0);
                        let (base_w, base_h) = if stage_w / stage_h > aspect {
                            (stage_h * aspect, stage_h)
                        } else {
                            (stage_w, stage_w / aspect)
                        };
                        let disp_w = base_w * zoom;
                        let disp_h = base_h * zoom;
                        let max_pan_x = ((disp_w - stage_w) * 0.5).max(0.0);
                        let max_pan_y = ((disp_h - stage_h) * 0.5).max(0.0);
                        let pan_x = self.cull_pan.0.clamp(-max_pan_x, max_pan_x);
                        let pan_y = self.cull_pan.1.clamp(-max_pan_y, max_pan_y);
                        let img_left = (stage_w - disp_w) * 0.5 + pan_x;
                        let img_top = (stage_h - disp_h) * 0.5 + pan_y;
                        let img_radius = if zoom > 1.01 { 0. } else { 20. };

                        div()
                            .id(SharedString::from(format!("cull-pane-{slot_idx}")))
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .rounded(px(pane_radius))
                            .overflow_hidden()
                            .bg(t.surface_container())
                            .when(zoom > 1.01, |el| el.cursor_grab())
                            .when(zoom <= 1.01, |el| el.cursor_pointer())
                            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                                cx.stop_propagation();
                                let dy = match ev.delta {
                                    ScrollDelta::Lines(p) => p.y,
                                    ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
                                };
                                if dy > 0.05 {
                                    this.adjust_cull_zoom(1.18, cx);
                                } else if dy < -0.05 {
                                    this.adjust_cull_zoom(1.0 / 1.18, cx);
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    this.cull_focused_slot = slot_idx;
                                    if this.cull_zoom > 1.01 {
                                        this.dragging_cull_pan = true;
                                        this.cull_pan_last =
                                            (f32::from(ev.position.x), f32::from(ev.position.y));
                                    }
                                    cx.notify();
                                }),
                            )
                            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                                if this.dragging_cull_pan {
                                    let mx = f32::from(ev.position.x);
                                    let my = f32::from(ev.position.y);
                                    let dx = mx - this.cull_pan_last.0;
                                    let dy = my - this.cull_pan_last.1;
                                    this.cull_pan_last = (mx, my);
                                    this.pan_cull_by(dx, dy, max_pan_x, max_pan_y, cx);
                                }
                            }))
                            // Aspect-fitted photo canvas synchronized across all panes with native SDF rounded corners
                            .child(
                                div()
                                    .absolute()
                                    .left(px(img_left))
                                    .top(px(img_top))
                                    .w(px(disp_w))
                                    .h(px(disp_h))
                                    .when(is_dropped, |el| el.opacity(0.32))
                                    .when_some(img_arc, |el, im| {
                                        el.child(
                                            img(im)
                                                .size_full()
                                                .rounded(px(img_radius))
                                                .object_fit(ObjectFit::Fill),
                                        )
                                    }),
                            )
                            // Subtle centered M3E focus pill indicator
                            .when(is_focused, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top(px(8.))
                                        .left_0()
                                        .right_0()
                                        .flex()
                                        .justify_center()
                                        .child(
                                            div()
                                                .w(px(52.))
                                                .h(px(4.))
                                                .rounded_full()
                                                .bg(t.primary()),
                                        ),
                                )
                            })
                            // Top-left rank & decision badge (no # prefix)
                            .child(
                                div()
                                    .absolute()
                                    .top(px(12.))
                                    .left(px(12.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .h(px(30.))
                                            .px(px(12.))
                                            .rounded(px(11.))
                                            .bg(if is_kept {
                                                t.tertiary_container()
                                            } else if is_dropped {
                                                t.error_container()
                                            } else if is_best {
                                                t.primary_container()
                                            } else {
                                                t.overlay_dark()
                                            })
                                            .text_color(if is_kept {
                                                t.on_tertiary_container()
                                            } else if is_dropped {
                                                t.on_error_container()
                                            } else if is_best {
                                                t.on_primary_container()
                                            } else {
                                                t.on_surface()
                                            })
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .flex()
                                            .items_center()
                                            .child(format!(
                                                "{}{frame_rank}",
                                                if is_best { "★ " } else { "" }
                                            )),
                                    )
                                    .when(!hires_ready, |row| {
                                        row.child(
                                            div()
                                                .h(px(28.))
                                                .px(px(10.))
                                                .rounded(px(10.))
                                                .bg(t.overlay_dark())
                                                .text_color(t.on_surface_variant())
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .flex()
                                                .items_center()
                                                .child("HD…"),
                                        )
                                    }),
                            )
                            // Per-pane crystal-clear Keep / Drop / Edit pill bar
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(12.))
                                    .left(px(12.))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .p(px(4.))
                                    .rounded_full()
                                    .bg(t.overlay_dark())
                                    .shadow(theme::floating_shadow())
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "pane-keep-{slot_idx}"
                                            )))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.cull_focused_slot = slot_idx;
                                                this.set_decision(
                                                    photo_idx,
                                                    PhotoDecision::Kept,
                                                    cx,
                                                );
                                            }))
                                            .cursor_pointer()
                                            .h(px(34.))
                                            .px(px(13.))
                                            .rounded_full()
                                            .bg(if is_kept {
                                                t.tertiary()
                                            } else {
                                                t.surface_high()
                                            })
                                            .hover(|s| s.opacity(0.92))
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(icon(
                                                "icons/check.svg",
                                                px(14.),
                                                if is_kept {
                                                    t.on_tertiary()
                                                } else {
                                                    t.on_surface()
                                                },
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(if is_kept {
                                                        t.on_tertiary()
                                                    } else {
                                                        t.on_surface()
                                                    })
                                                    .child(if is_kept { "Kept" } else { "Keep" }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "pane-drop-{slot_idx}"
                                            )))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.cull_focused_slot = slot_idx;
                                                this.set_decision(
                                                    photo_idx,
                                                    PhotoDecision::Dropped,
                                                    cx,
                                                );
                                            }))
                                            .cursor_pointer()
                                            .h(px(34.))
                                            .px(px(12.))
                                            .rounded_full()
                                            .bg(if is_dropped {
                                                t.error_container()
                                            } else {
                                                t.surface_high()
                                            })
                                            .hover(|s| s.opacity(0.92))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(icon(
                                                "icons/x.svg",
                                                px(13.),
                                                if is_dropped {
                                                    t.on_error_container()
                                                } else {
                                                    t.on_surface_variant()
                                                },
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(if is_dropped {
                                                        t.on_error_container()
                                                    } else {
                                                        t.on_surface_variant()
                                                    })
                                                    .child("Drop"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "pane-edit-{slot_idx}"
                                            )))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_darkroom(photo_idx, cx);
                                            }))
                                            .cursor_pointer()
                                            .h(px(34.))
                                            .px(px(12.))
                                            .rounded_full()
                                            .bg(t.surface_high())
                                            .hover(|s| s.bg(t.surface_highest()))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(icon("icons/edit.svg", px(14.), t.on_surface()))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(t.on_surface())
                                                    .child("Edit"),
                                            ),
                                    ),
                            )
                    }))
                    // Shared synchronized zoom control pill
                    .child(self.render_cull_zoom_pill(t, zoom, cx)),
            )
            // Centered M3E filmstrip (no redundant frame count label, no # prefixes)
            .child(
                div()
                    .h(px(strip_h))
                    .w_full()
                    .px(px(10.))
                    .rounded(px(20.))
                    .bg(t.surface_low())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("cull-strip")
                            .max_w_full()
                            .overflow_x_scroll()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(stack.photo_indices.iter().enumerate().map(|(pos, &p_idx)| {
                                let p = &self.photos[p_idx];
                                let shown_slot = slots.iter().position(|&id| id == p_idx);
                                let focused = shown_slot == Some(self.cull_focused_slot);
                                let thumb = self.thumbs.get(&p_idx).cloned();

                                let mut th = div()
                                    .id(SharedString::from(format!("strip-{p_idx}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_cull_filmstrip_photo(p_idx, cx);
                                    }))
                                    .cursor_pointer()
                                    .relative()
                                    .flex_shrink_0()
                                    .w(px(62.))
                                    .h(px(62.))
                                    .rounded(px(15.))
                                    .bg(t.surface_container())
                                    .when(p.decision == PhotoDecision::Dropped, |el| {
                                        el.opacity(0.32)
                                    });

                                if let Some(im) = thumb {
                                    th = th.child(
                                        img(im)
                                            .size_full()
                                            .rounded(px(15.))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                }
                                th = th.child(
                                    div()
                                        .absolute()
                                        .top(px(5.))
                                        .left(px(5.))
                                        .min_w(px(22.))
                                        .h(px(22.))
                                        .px(px(5.))
                                        .rounded(px(7.))
                                        .bg(if focused {
                                            t.primary()
                                        } else {
                                            t.overlay_dark()
                                        })
                                        .text_color(if focused {
                                            t.on_primary()
                                        } else {
                                            t.on_surface()
                                        })
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::BOLD)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(format!("{}", pos + 1)),
                                );
                                if p.decision != PhotoDecision::Undecided {
                                    th = th.child(
                                        div()
                                            .absolute()
                                            .bottom(px(5.))
                                            .left(px(12.))
                                            .right(px(12.))
                                            .h(px(4.))
                                            .rounded_full()
                                            .bg(if p.decision == PhotoDecision::Kept {
                                                t.tertiary()
                                            } else {
                                                t.error()
                                            }),
                                    );
                                }
                                th
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_cull_zoom_pill(
        &self,
        t: Theme,
        zoom: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .absolute()
            .right(px(14.))
            .bottom(px(14.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .h(px(40.))
            .p(px(4.))
            .rounded_full()
            .bg(t.surface_high())
            .shadow(theme::floating_shadow())
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .id("cull-zoom-out")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.adjust_cull_zoom(0.8, cx);
                    }))
                    .cursor_pointer()
                    .w(px(32.))
                    .h(px(32.))
                    .rounded_full()
                    .hover(|s| s.bg(t.surface_highest()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("icons/zoom-out.svg", px(16.), t.on_surface())),
            )
            .child(
                div()
                    .id("cull-zoom-reset")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_cull_view(cx);
                    }))
                    .cursor_pointer()
                    .h(px(32.))
                    .px(px(10.))
                    .rounded_full()
                    .hover(|s| s.bg(t.surface_highest()))
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.on_surface())
                    .child(format!("{:.0}%", zoom * 100.0)),
            )
            .child(
                div()
                    .id("cull-zoom-in")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.adjust_cull_zoom(1.25, cx);
                    }))
                    .cursor_pointer()
                    .w(px(32.))
                    .h(px(32.))
                    .rounded_full()
                    .hover(|s| s.bg(t.surface_highest()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("icons/zoom-in.svg", px(16.), t.on_surface())),
            )
    }

    // === OVERLAY TOURNAMENT COMPARE MODE (HOLD SPACE TO FLICKER A <-> B) ===
    fn render_cull_overlay(
        &self,
        t: Theme,
        viewport_w: f32,
        viewport_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(stack) = self.stacks.get(self.active_stack_idx) else {
            return div().size_full().into_any_element();
        };
        let Some(ov) = self.cull_overlay.as_ref() else {
            return div().size_full().into_any_element();
        };
        let visible_idx = ov.visible_photo();
        let showing_b = ov.show_challenger && ov.challenger.is_some();
        let photo = &self.photos[visible_idx];
        let rank_of = |pid: usize| -> usize {
            stack
                .photo_indices
                .iter()
                .position(|&i| i == pid)
                .map(|p| p + 1)
                .unwrap_or(1)
        };
        let champ_rank = rank_of(ov.champ);
        let chall_rank = ov.challenger.map(rank_of);
        let is_done = ov.is_done();
        let round_cur = ov.current_round();
        let round_tot = ov.total_rounds().max(1);
        let loser_n = stack.photo_indices.len().saturating_sub(1);

        let strip_h = 80.0f32;
        let stage_w = (viewport_w - 28.0).max(320.0);
        let stage_h = (viewport_h - 66.0 - strip_h - 24.0).max(260.0);
        let zoom = self.cull_zoom.clamp(1.0, 6.0);
        let aspect = photo.aspect.clamp(0.25, 4.0);
        let (base_w, base_h) = if stage_w / stage_h > aspect {
            (stage_h * aspect, stage_h)
        } else {
            (stage_w, stage_w / aspect)
        };
        let disp_w = base_w * zoom;
        let disp_h = base_h * zoom;
        let max_pan_x = ((disp_w - stage_w) * 0.5).max(0.0);
        let max_pan_y = ((disp_h - stage_h) * 0.5).max(0.0);
        let pan_x = self.cull_pan.0.clamp(-max_pan_x, max_pan_x);
        let pan_y = self.cull_pan.1.clamp(-max_pan_y, max_pan_y);
        let img_left = (stage_w - disp_w) * 0.5 + pan_x;
        let img_top = (stage_h - disp_h) * 0.5 + pan_y;
        let img_radius = if zoom > 1.01 { 0. } else { 20. };

        let img_arc = self
            .cull_full_imgs
            .get(&visible_idx)
            .or_else(|| self.thumbs.get(&visible_idx))
            .cloned();

        div()
            .size_full()
            .px(px(14.))
            .pb(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .id("cull-overlay-stage")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .rounded(px(20.))
                    .overflow_hidden()
                    .bg(t.surface_container())
                    .when(zoom > 1.01, |el| el.cursor_grab())
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                        cx.stop_propagation();
                        let dy = match ev.delta {
                            ScrollDelta::Lines(p) => p.y,
                            ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
                        };
                        if dy > 0.05 {
                            this.adjust_cull_zoom(1.18, cx);
                        } else if dy < -0.05 {
                            this.adjust_cull_zoom(1.0 / 1.18, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, _| {
                            if this.cull_zoom > 1.01 {
                                this.dragging_cull_pan = true;
                                this.cull_pan_last =
                                    (f32::from(ev.position.x), f32::from(ev.position.y));
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        if this.dragging_cull_pan {
                            let mx = f32::from(ev.position.x);
                            let my = f32::from(ev.position.y);
                            let dx = mx - this.cull_pan_last.0;
                            let dy = my - this.cull_pan_last.1;
                            this.cull_pan_last = (mx, my);
                            this.pan_cull_by(dx, dy, max_pan_x, max_pan_y, cx);
                        }
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(px(img_left))
                            .top(px(img_top))
                            .w(px(disp_w))
                            .h(px(disp_h))
                            .when_some(img_arc, |el, im| {
                                el.child(
                                    img(im)
                                        .size_full()
                                        .rounded(px(img_radius))
                                        .object_fit(ObjectFit::Fill),
                                )
                            }),
                    )
                    // Top-left active slot badge (A vs B) + round counter
                    .child(
                        div()
                            .absolute()
                            .top(px(14.))
                            .left(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .h(px(34.))
                                    .px(px(14.))
                                    .rounded_full()
                                    .bg(if is_done {
                                        t.tertiary_container()
                                    } else if showing_b {
                                        t.primary()
                                    } else {
                                        t.overlay_dark()
                                    })
                                    .text_color(if is_done {
                                        t.on_tertiary_container()
                                    } else if showing_b {
                                        t.on_primary()
                                    } else {
                                        t.on_surface()
                                    })
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .flex()
                                    .items_center()
                                    .child(if is_done {
                                        format!("★ Winner · {champ_rank}")
                                    } else if showing_b {
                                        format!("B · {}", chall_rank.unwrap_or(2))
                                    } else {
                                        format!("A · {champ_rank}")
                                    }),
                            )
                            .when(!is_done, |row| {
                                row.child(
                                    div()
                                        .h(px(34.))
                                        .px(px(12.))
                                        .rounded_full()
                                        .bg(t.overlay_dark())
                                        .text_color(t.on_surface_variant())
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .flex()
                                        .items_center()
                                        .child(format!("{round_cur} / {round_tot}")),
                                )
                            }),
                    )
                    // Bottom-center floating Overlay tournament controls
                    .child(
                        div()
                            .absolute()
                            .bottom(px(14.))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .p(px(5.))
                                    .rounded_full()
                                    .bg(t.overlay_dark())
                                    .shadow(theme::floating_shadow())
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .when(!is_done, |bar| {
                                        let b_rank = chall_rank.unwrap_or(2);
                                        bar.child(
                                            div()
                                                .id("ov-pick-a")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.overlay_pick(false, cx);
                                                }))
                                                .cursor_pointer()
                                                .h(px(40.))
                                                .px(px(16.))
                                                .rounded_full()
                                                .bg(if !showing_b {
                                                    t.primary()
                                                } else {
                                                    t.surface_high()
                                                })
                                                .hover(|s| s.opacity(0.92))
                                                .text_color(if !showing_b {
                                                    t.on_primary()
                                                } else {
                                                    t.on_surface()
                                                })
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(icon(
                                                    "icons/check.svg",
                                                    px(15.),
                                                    if !showing_b {
                                                        t.on_primary()
                                                    } else {
                                                        t.on_surface()
                                                    },
                                                ))
                                                .child(format!("Keep A ({champ_rank})")),
                                        )
                                        .child(
                                            div()
                                                .id("ov-hold-b")
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        if let Some(o) =
                                                            this.cull_overlay.as_mut()
                                                            && o.challenger.is_some()
                                                        {
                                                            o.show_challenger = true;
                                                            cx.notify();
                                                        }
                                                    }),
                                                )
                                                .cursor_pointer()
                                                .h(px(40.))
                                                .px(px(16.))
                                                .rounded_full()
                                                .bg(if showing_b {
                                                    t.primary_container()
                                                } else {
                                                    t.surface_container()
                                                })
                                                .text_color(if showing_b {
                                                    t.on_primary_container()
                                                } else {
                                                    t.on_surface_variant()
                                                })
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .flex()
                                                .items_center()
                                                .child("Hold Space: B"),
                                        )
                                        .child(
                                            div()
                                                .id("ov-pick-b")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.overlay_pick(true, cx);
                                                }))
                                                .cursor_pointer()
                                                .h(px(40.))
                                                .px(px(16.))
                                                .rounded_full()
                                                .bg(if showing_b {
                                                    t.primary()
                                                } else {
                                                    t.surface_high()
                                                })
                                                .hover(|s| s.opacity(0.92))
                                                .text_color(if showing_b {
                                                    t.on_primary()
                                                } else {
                                                    t.on_surface()
                                                })
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(icon(
                                                    "icons/check.svg",
                                                    px(15.),
                                                    if showing_b {
                                                        t.on_primary()
                                                    } else {
                                                        t.on_surface()
                                                    },
                                                ))
                                                .child(format!("Keep B ({b_rank})")),
                                        )
                                    })
                                    .when(is_done, |bar| {
                                        bar.child(
                                            div()
                                                .id("ov-keep-winner")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.overlay_keep_winner_only(cx);
                                                }))
                                                .cursor_pointer()
                                                .h(px(40.))
                                                .px(px(16.))
                                                .rounded_full()
                                                .bg(t.tertiary())
                                                .hover(|s| s.opacity(0.92))
                                                .text_color(t.on_tertiary())
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(icon("icons/check.svg", px(15.), t.on_tertiary()))
                                                .child("Mark winner best"),
                                        )
                                        .child(
                                            div()
                                                .id("ov-drop-losers")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.overlay_drop_losers(cx);
                                                }))
                                                .cursor_pointer()
                                                .h(px(40.))
                                                .px(px(16.))
                                                .rounded_full()
                                                .bg(t.error_container())
                                                .hover(|s| s.opacity(0.92))
                                                .text_color(t.on_error_container())
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(icon(
                                                    "icons/trash.svg",
                                                    px(15.),
                                                    t.on_error_container(),
                                                ))
                                                .child(format!("Drop {loser_n} losers")),
                                        )
                                        .child(
                                            div()
                                                .id("ov-restart")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.overlay_restart(cx);
                                                }))
                                                .cursor_pointer()
                                                .w(px(40.))
                                                .h(px(40.))
                                                .rounded_full()
                                                .bg(t.surface_high())
                                                .hover(|s| s.bg(t.surface_highest()))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon("icons/reset.svg", px(16.), t.on_surface())),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("ov-edit-current")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_darkroom(visible_idx, cx);
                                            }))
                                            .cursor_pointer()
                                            .h(px(40.))
                                            .px(px(14.))
                                            .rounded_full()
                                            .bg(t.surface_high())
                                            .hover(|s| s.bg(t.surface_highest()))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(icon("icons/edit.svg", px(14.), t.on_surface()))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(t.on_surface())
                                                    .child("Edit"),
                                            ),
                                    ),
                            ),
                    )
                    .child(self.render_cull_zoom_pill(t, zoom, cx)),
            )
            // Centered filmstrip showing A / B / eliminated status
            .child(
                div()
                    .h(px(strip_h))
                    .w_full()
                    .px(px(10.))
                    .rounded(px(20.))
                    .bg(t.surface_low())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("cull-overlay-strip")
                            .max_w_full()
                            .overflow_x_scroll()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(stack.photo_indices.iter().enumerate().map(|(pos, &p_idx)| {
                                let is_a = p_idx == ov.champ;
                                let is_b = ov.challenger == Some(p_idx);
                                let is_loser = ov.losers.contains(&p_idx);
                                let is_visible = p_idx == visible_idx;
                                let thumb = self.thumbs.get(&p_idx).cloned();

                                let mut th = div()
                                    .id(SharedString::from(format!("ov-strip-{p_idx}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_cull_filmstrip_photo(p_idx, cx);
                                    }))
                                    .cursor_pointer()
                                    .relative()
                                    .flex_shrink_0()
                                    .w(px(62.))
                                    .h(px(62.))
                                    .rounded(px(15.))
                                    .bg(t.surface_container())
                                    .when(is_loser, |el| el.opacity(0.32));

                                if let Some(im) = thumb {
                                    th = th.child(
                                        img(im)
                                            .size_full()
                                            .rounded(px(15.))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                }
                                let badge = if is_a {
                                    if is_done { "★".to_string() } else { "A".to_string() }
                                } else if is_b {
                                    "B".to_string()
                                } else {
                                    format!("{}", pos + 1)
                                };
                                th.child(
                                    div()
                                        .absolute()
                                        .top(px(5.))
                                        .left(px(5.))
                                        .min_w(px(22.))
                                        .h(px(22.))
                                        .px(px(5.))
                                        .rounded(px(7.))
                                        .bg(if is_visible {
                                            t.primary()
                                        } else if is_a || is_b {
                                            t.primary_container()
                                        } else {
                                            t.overlay_dark()
                                        })
                                        .text_color(if is_visible {
                                            t.on_primary()
                                        } else if is_a || is_b {
                                            t.on_primary_container()
                                        } else {
                                            t.on_surface()
                                        })
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::BOLD)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(badge),
                                )
                            })),
                    ),
            )
            .into_any_element()
    }

    // === SCREEN 3 & 4: DARKROOM (HI-RES CROSSFADE, SEMANTIC BIPOLAR FADERS, SPLIT SAVE) ===
    fn render_darkroom(
        &mut self,
        t: Theme,
        viewport_w: f32,
        viewport_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return div().size_full().into_any_element();
        };
        if self.split_compare {
            return self
                .render_split_compare(t, viewport_w, cx)
                .into_any_element();
        }

        if self.darkroom_tab == DarkroomTab::DoubleExposure {
            let pick_ids: Vec<usize> = self.stacks.iter().take(24).map(|s| s.best_idx).collect();
            self.ensure_visible_thumbs_loaded(&pick_ids);
        }

        let photo = &self.photos[photo_idx];
        let has_mask = photo.recipe.active_mask.is_some();
        let mask_inverted = photo
            .recipe
            .active_mask
            .as_ref()
            .is_some_and(|m| m.inverted);
        let turns = photo.recipe.crop_doc.quarter_turns % 4;
        let sample_radius = photo.recipe.color_pick.sample_radius;
        let (src_w, src_h) = self
            .full_cache
            .get(&photo_idx)
            .map(|im| {
                if turns % 2 == 1 {
                    (im.height().max(1) as f32, im.width().max(1) as f32)
                } else {
                    (im.width().max(1) as f32, im.height().max(1) as f32)
                }
            })
            .unwrap_or_else(|| {
                if turns % 2 == 1 {
                    (photo.height.max(1) as f32, photo.width.max(1) as f32)
                } else {
                    (photo.width.max(1) as f32, photo.height.max(1) as f32)
                }
            });
        let crop_rect = photo.recipe.crop_doc.crop_rect;
        let is_crop_tab = self.darkroom_tab == DarkroomTab::CropDoc;
        let crop_aspect_scale = if !is_crop_tab && photo.recipe.crop_doc.has_crop() {
            let cw = (crop_rect[2] - crop_rect[0]).max(0.05);
            let ch = (crop_rect[3] - crop_rect[1]).max(0.05);
            cw / ch
        } else {
            1.0
        };
        let photo_aspect = ((src_w / src_h) * crop_aspect_scale).clamp(0.25, 4.0);

        let sidebar_w = 336.0f32;
        let header_h = 66.0f32;
        let left_offset = if self.panel_hidden {
            14.0
        } else {
            14.0 + sidebar_w + 16.0
        };
        let crop_pad = if is_crop_tab { 32.0 } else { 0.0 };
        let stage_w = (viewport_w - left_offset - 16.0 - crop_pad).max(320.0);
        let stage_h = (viewport_h - header_h - 16.0 - crop_pad).max(260.0);

        let (base_w, base_h) = if stage_w / stage_h > photo_aspect {
            let h = stage_h;
            (h * photo_aspect, h)
        } else {
            let w = stage_w;
            (w, w / photo_aspect)
        };
        let zoom = self.darkroom_zoom.clamp(1.0, 6.0);
        let disp_w = base_w * zoom;
        let disp_h = base_h * zoom;
        let outer_stage_w = stage_w + crop_pad;
        let outer_stage_h = stage_h + crop_pad;
        let max_pan_x = ((disp_w - outer_stage_w) * 0.5).max(0.0);
        let max_pan_y = ((disp_h - outer_stage_h) * 0.5).max(0.0);
        let pan_x = self.darkroom_pan.0.clamp(-max_pan_x, max_pan_x);
        let pan_y = self.darkroom_pan.1.clamp(-max_pan_y, max_pan_y);
        let img_left_local = (outer_stage_w - disp_w) * 0.5 + pan_x;
        let img_top_local = (outer_stage_h - disp_h) * 0.5 + pan_y;
        let img_origin_x = left_offset + img_left_local;
        let img_origin_y = header_h + img_top_local;
        self.darkroom_stage_rect = (img_origin_x, img_origin_y, disp_w, disp_h);

        let thumb_fallback = self.darkroom_thumb_fallback.clone();
        let stage_img = if self.darkroom_hold_original {
            self.darkroom_original.clone()
        } else {
            self.darkroom_edited
                .clone()
                .or_else(|| self.darkroom_original.clone())
        };
        let hires_loaded = self.darkroom_hires_loaded;
        let fade_alpha = self.darkroom_fade_alpha;
        let ai_busy = self.is_ai_busy();
        let is_color_pick = self.darkroom_tab == DarkroomTab::ColorPick && !ai_busy;
        let is_mask_click =
            self.darkroom_tab == DarkroomTab::Tone && (self.mask_tool_active || has_mask) && !ai_busy;
        let picker_ring_px = (sample_radius as f32 * 2.0 * (disp_w / src_w)).clamp(10.0, 140.0);
        let photo_radius = if zoom > 1.01 { 0. } else { 16. };
        let stroke_points = self.selection_stroke.clone();
        let stroke_is_add = self.selection_mode == SelectionMode::Add;

        div()
            .size_full()
            .px(px(14.))
            .pb(px(14.))
            .flex()
            .gap(px(16.))
            .when(!self.panel_hidden, |el| {
                el.child(
                    // Unified M3E Side Sheet (controls sit directly on the sheet — zero nested card-per-slider!)
                    div()
                        .w(px(sidebar_w))
                        .h_full()
                        .p(px(18.))
                        .rounded(px(28.))
                        .bg(t.surface_low())
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .when(has_mask, |col| {
                            col.child(
                                div()
                                    .h(px(44.))
                                    .px(px(14.))
                                    .rounded_full()
                                    .bg(t.primary_container())
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.))
                                            .when_some(self.mask_silhouette.clone(), |el, sil| {
                                                el.child(
                                                    div()
                                                        .w(px(24.))
                                                        .h(px(24.))
                                                        .rounded(px(7.))
                                                        .child(
                                                            img(sil)
                                                                .size_full()
                                                                .rounded(px(7.)),
                                                        ),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.on_primary_container())
                                                    .child(if mask_inverted {
                                                        "Mask (Inverted)"
                                                    } else {
                                                        "Mask"
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("clear-mask-btn")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.clear_active_mask(cx);
                                            }))
                                            .cursor_pointer()
                                            .w(px(30.))
                                            .h(px(30.))
                                            .rounded_full()
                                            .hover(|s| s.bg(theme::hex_alpha(0x000000, 0x22)))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/x.svg",
                                                px(15.),
                                                t.on_primary_container(),
                                            )),
                                    ),
                            )
                        })
                        .child(match self.darkroom_tab {
                            DarkroomTab::Tone => {
                                self.render_tone_panel(t, photo_idx, cx).into_any_element()
                            }
                            DarkroomTab::ColorPick => self
                                .render_color_pick_panel(t, photo_idx, cx)
                                .into_any_element(),
                            DarkroomTab::DoubleExposure => self
                                .render_double_exp_panel(t, photo_idx, cx)
                                .into_any_element(),
                            DarkroomTab::CropDoc => self
                                .render_crop_doc_panel(t, photo_idx, cx)
                                .into_any_element(),
                        }),
                )
            })
            .child(
                // Seamless canvas stage directly on surface_dim (no empty gray letterbox pillars!)
                div()
                    .id("darkroom-photo-stage")
                    .relative()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .when(is_color_pick || is_mask_click, |el| el.cursor_crosshair())
                    .when(zoom > 1.01 && !is_color_pick && !is_mask_click && !is_crop_tab, |el| {
                        el.cursor_grab()
                    })
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                        let dy = match ev.delta {
                            ScrollDelta::Lines(p) => p.y,
                            ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
                        };
                        if dy > 0.05 {
                            this.adjust_darkroom_zoom(1.16, cx);
                        } else if dy < -0.05 {
                            this.adjust_darkroom_zoom(1.0 / 1.16, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, ev: &MouseDownEvent, _, _| {
                            if this.darkroom_zoom > 1.01 {
                                this.dragging_pan = true;
                                this.pan_last_pos =
                                    (f32::from(ev.position.x), f32::from(ev.position.y));
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if this.is_ai_busy() {
                                return;
                            }
                            if is_mask_click {
                                let u =
                                    (f32::from(ev.position.x) - img_origin_x) / disp_w.max(1.0);
                                let v =
                                    (f32::from(ev.position.y) - img_origin_y) / disp_h.max(1.0);
                                this.begin_selection_stroke(u, v, cx);
                            } else if is_color_pick {
                                let u =
                                    (f32::from(ev.position.x) - img_origin_x) / disp_w.max(1.0);
                                let v =
                                    (f32::from(ev.position.y) - img_origin_y) / disp_h.max(1.0);
                                this.handle_stage_click(u, v, cx);
                            } else if !is_crop_tab && this.darkroom_zoom > 1.01 {
                                this.dragging_pan = true;
                                this.pan_last_pos =
                                    (f32::from(ev.position.x), f32::from(ev.position.y));
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        let mx = f32::from(ev.position.x);
                        let my = f32::from(ev.position.y);
                        if this.dragging_pan {
                            let dx = mx - this.pan_last_pos.0;
                            let dy = my - this.pan_last_pos.1;
                            this.pan_last_pos = (mx, my);
                            this.pan_darkroom_by(dx, dy, max_pan_x, max_pan_y, cx);
                        } else if is_color_pick {
                            let u = (mx - img_origin_x) / disp_w.max(1.0);
                            let v = (my - img_origin_y) / disp_h.max(1.0);
                            if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
                                this.color_pick_cursor = Some((u, v));
                                cx.notify();
                            }
                        }
                    }))
                    .child(
                        // Smooth 160ms crossfade from preview thumb to sharp hi-res frame
                        div()
                            .absolute()
                            .left(px(img_left_local))
                            .top(px(img_top_local))
                            .w(px(disp_w))
                            .h(px(disp_h))
                            .when(!hires_loaded || fade_alpha < 0.99, |el| {
                                el.when_some(thumb_fallback, |el2, im| {
                                    el2.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .child(
                                                img(im)
                                                    .size_full()
                                                    .rounded(px(photo_radius))
                                                    .object_fit(ObjectFit::Fill),
                                            ),
                                    )
                                })
                            })
                            .when(hires_loaded, |el| {
                                el.when_some(stage_img, |el2, im| {
                                    el2.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .opacity(fade_alpha)
                                            .child(
                                                img(im)
                                                    .size_full()
                                                    .rounded(px(photo_radius))
                                                    .object_fit(ObjectFit::Fill),
                                            ),
                                    )
                                })
                            })
                            // Live interactive M3E Crop Box on Crop tab!
                            .when(is_crop_tab, |el| {
                                let [cx0, cy0, cx1, cy1] = crop_rect;
                                let bx = cx0 * disp_w;
                                let by = cy0 * disp_h;
                                let bw = ((cx1 - cx0) * disp_w).max(24.0);
                                let bh = ((cy1 - cy0) * disp_h).max(24.0);
                                let scrim = theme::hex_alpha(0x000000, 0x99);
                                let line_c = theme::hex_alpha(0xFFFFFF, 0x48);
                                el
                                    // Dimmed scrim outside crop box (4 strips)
                                    .child(div().absolute().top_0().left_0().right_0().h(px(by)).bg(scrim))
                                    .child(div().absolute().top(px(by + bh)).bottom_0().left_0().right_0().bg(scrim))
                                    .child(div().absolute().top(px(by)).h(px(bh)).left_0().w(px(bx)).bg(scrim))
                                    .child(div().absolute().top(px(by)).h(px(bh)).left(px(bx + bw)).right_0().bg(scrim))
                                    // Interactive crop frame (drag inside to move)
                                    .child(
                                        div()
                                            .id("crop-box-move")
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.begin_crop_drag(
                                                        CropHandle::Move,
                                                        f32::from(ev.position.x),
                                                        f32::from(ev.position.y),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .cursor_move()
                                            .absolute()
                                            .left(px(bx))
                                            .top(px(by))
                                            .w(px(bw))
                                            .h(px(bh))
                                            .border_2()
                                            .border_color(t.primary())
                                            // Rule-of-thirds gridlines
                                            .child(div().absolute().top(relative(1.0 / 3.0)).left_0().right_0().h(px(1.)).bg(line_c))
                                            .child(div().absolute().top(relative(2.0 / 3.0)).left_0().right_0().h(px(1.)).bg(line_c))
                                            .child(div().absolute().left(relative(1.0 / 3.0)).top_0().bottom_0().w(px(1.)).bg(line_c))
                                            .child(div().absolute().left(relative(2.0 / 3.0)).top_0().bottom_0().w(px(1.)).bg(line_c))
                                            // Edge drag strips
                                            .child(self.crop_edge_handle(CropHandle::Top, "crop-e-t", true, false, cx))
                                            .child(self.crop_edge_handle(CropHandle::Bottom, "crop-e-b", true, true, cx))
                                            .child(self.crop_edge_handle(CropHandle::Left, "crop-e-l", false, false, cx))
                                            .child(self.crop_edge_handle(CropHandle::Right, "crop-e-r", false, true, cx))
                                            // 4 crisp M3E corner pill handles
                                            .child(self.crop_corner_handle(t, CropHandle::TopLeft, "crop-c-tl", false, false, cx))
                                            .child(self.crop_corner_handle(t, CropHandle::TopRight, "crop-c-tr", true, false, cx))
                                            .child(self.crop_corner_handle(t, CropHandle::BottomLeft, "crop-c-bl", false, true, cx))
                                            .child(self.crop_corner_handle(t, CropHandle::BottomRight, "crop-c-br", true, true, cx)),
                                    )
                            })
                            .when(is_color_pick, |el| {
                                el.when_some(self.color_pick_cursor, |el2, (cu, cv)| {
                                    let cx_px = cu * disp_w - picker_ring_px * 0.5;
                                    let cy_px = cv * disp_h - picker_ring_px * 0.5;
                                    el2.child(
                                        div()
                                            .absolute()
                                            .left(px(cx_px))
                                            .top(px(cy_px))
                                            .w(px(picker_ring_px))
                                            .h(px(picker_ring_px))
                                            .rounded_full()
                                            .border_2()
                                            .border_color(t.primary())
                                            .bg(theme::hex_alpha(0xFFFFFF, 0x18)),
                                    )
                                })
                            })
                            // Live luminous mobile-style Selection +/- drag trail
                            .when(self.selection_dragging && !stroke_points.is_empty(), |el| {
                                let dot_color = if stroke_is_add {
                                    theme::hex_alpha(0xDCE6FF, 0xD8)
                                } else {
                                    theme::hex_alpha(0xFF9B9B, 0xD8)
                                };
                                let ring_color = if stroke_is_add {
                                    theme::hex_alpha(0xFFFFFF, 0xF0)
                                } else {
                                    theme::hex_alpha(0xFF5A5A, 0xF0)
                                };
                                el.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .children(stroke_points.into_iter().map(|(su, sv)| {
                                            div()
                                                .absolute()
                                                .left(px(su * disp_w - 6.0))
                                                .top(px(sv * disp_h - 6.0))
                                                .w(px(12.))
                                                .h(px(12.))
                                                .rounded_full()
                                                .bg(dot_color)
                                                .border_1()
                                                .border_color(ring_color)
                                        })),
                                )
                            })
                            // Gemini-imagegen-style full-photo animated aurora shimmer overlay (single source of progress + Cancel!)
                            .when(ai_busy, |el| {
                                let phase = self.ai_anim_phase;
                                let prog = self.ai_progress.clone().unwrap_or(atelje_core::AiProgress {
                                    stage: if self.ai_active_label.is_empty() {
                                        "Processing…".into()
                                    } else {
                                        self.ai_active_label.clone()
                                    },
                                    fraction: 0.08,
                                });
                                let frac = prog.fraction.clamp(0.05, 0.99);
                                // Smoothly drifting iridescent aurora orbs & diagonal light sheen across the whole photo
                                let orb1_x = ((phase * 0.72).sin() * 0.34 + 0.28) * disp_w;
                                let orb1_y = ((phase * 0.54).cos() * 0.28 + 0.30) * disp_h;
                                let orb2_x = ((phase * 0.61 + 2.1).cos() * 0.34 + 0.68) * disp_w;
                                let orb2_y = ((phase * 0.68 + 1.2).sin() * 0.28 + 0.66) * disp_h;
                                let orb3_x = ((phase * 0.48 + 4.0).sin() * 0.30 + 0.50) * disp_w;
                                let orb3_y = ((phase * 0.80 + 0.5).cos() * 0.25 + 0.48) * disp_h;
                                let sweep_x = (((phase * 0.46) % 1.6) - 0.3) * disp_w;
                                let pulse = 0.78 + 0.22 * (phase * 3.1).sin();
                                let orb_sz = disp_w.min(disp_h).clamp(240.0, 560.0);

                                el.child(
                                    div()
                                        .occlude()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .absolute()
                                        .inset_0()
                                        .rounded(px(photo_radius))
                                        .overflow_hidden()
                                        .bg(theme::hex_alpha(0x0B0D14, 0x72))
                                        // Drifting iridescent Gemini-style color mist layers
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(orb1_x - orb_sz * 0.6))
                                                .top(px(orb1_y - orb_sz * 0.6))
                                                .w(px(orb_sz * 1.2))
                                                .h(px(orb_sz * 1.2))
                                                .rounded_full()
                                                .bg(theme::hex_alpha(0x6C9BFF, 0x3A)),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(orb2_x - orb_sz * 0.55))
                                                .top(px(orb2_y - orb_sz * 0.55))
                                                .w(px(orb_sz * 1.1))
                                                .h(px(orb_sz * 1.1))
                                                .rounded_full()
                                                .bg(theme::hex_alpha(0xB985FF, 0x36)),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(orb3_x - orb_sz * 0.45))
                                                .top(px(orb3_y - orb_sz * 0.45))
                                                .w(px(orb_sz * 0.9))
                                                .h(px(orb_sz * 0.9))
                                                .rounded_full()
                                                .bg(theme::hex_alpha(0x6EE7E7, 0x2E)),
                                        )
                                        // Luminous sweeping shimmer band
                                        .child(
                                            div()
                                                .absolute()
                                                .top_0()
                                                .bottom_0()
                                                .left(px(sweep_x - disp_w * 0.14))
                                                .w(px(disp_w * 0.28))
                                                .bg(theme::hex_alpha(0xFFFFFF, 0x16)),
                                        )
                                        // Centered clean status + smooth progress + Cancel pill
                                        .child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .justify_center()
                                                .gap(px(14.))
                                                .child(
                                                    div()
                                                        .w(px(54.))
                                                        .h(px(54.))
                                                        .rounded_full()
                                                        .bg(theme::hex_alpha(0x161822, 0xC8))
                                                        .border_1()
                                                        .border_color(theme::hex_alpha(0xFFFFFF, 0x33))
                                                        .opacity(pulse)
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(icon(
                                                            "icons/sparkles.svg",
                                                            px(26.),
                                                            theme::hex(0xE8ECFF),
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(20.))
                                                        .py(px(14.))
                                                        .rounded(px(22.))
                                                        .bg(theme::hex_alpha(0x13151C, 0xD8))
                                                        .border_1()
                                                        .border_color(theme::hex_alpha(0xFFFFFF, 0x22))
                                                        .shadow(theme::dialog_shadow())
                                                        .flex()
                                                        .flex_col()
                                                        .items_center()
                                                        .gap(px(10.))
                                                        .child(
                                                            div()
                                                                .text_size(px(16.))
                                                                .font_weight(FontWeight::BOLD)
                                                                .text_color(theme::hex(0xF5F6FA))
                                                                .child(prog.stage),
                                                        )
                                                        .child(
                                                            div()
                                                                .w(px(210.))
                                                                .h(px(5.))
                                                                .rounded_full()
                                                                .bg(theme::hex_alpha(0xFFFFFF, 0x24))
                                                                .child(
                                                                    div()
                                                                        .h_full()
                                                                        .w(relative(frac))
                                                                        .rounded_full()
                                                                        .bg(theme::hex(0xDCE6FF)),
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("stage-ai-cancel")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.cancel_active_ai(cx);
                                                        }))
                                                        .cursor_pointer()
                                                        .h(px(38.))
                                                        .px(px(18.))
                                                        .rounded_full()
                                                        .bg(theme::hex_alpha(0x1B1D26, 0xE6))
                                                        .hover(|s| s.bg(theme::hex_alpha(0x2B2E3B, 0xF5)))
                                                        .border_1()
                                                        .border_color(theme::hex_alpha(0xFFFFFF, 0x2A))
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(7.))
                                                        .child(icon(
                                                            "icons/x.svg",
                                                            px(14.),
                                                            theme::hex(0xF3F4F8),
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_size(px(14.))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(theme::hex(0xF3F4F8))
                                                                .child("Cancel"),
                                                        ),
                                                ),
                                        ),
                                )
                            }),
                    )
                    // Hold-Space instant Original badge
                    .when(self.darkroom_hold_original && !ai_busy, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(14.))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .h(px(34.))
                                        .px(px(16.))
                                        .rounded_full()
                                        .bg(t.overlay_dark())
                                        .shadow(theme::floating_shadow())
                                        .text_color(t.on_surface())
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::BOLD)
                                        .flex()
                                        .items_center()
                                        .child("Original"),
                                ),
                        )
                    })
                    // Subtle loading badge while full-res decodes/downloads
                    .when(!hires_loaded && !ai_busy, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(14.))
                                .right(px(14.))
                                .h(px(34.))
                                .px(px(14.))
                                .rounded_full()
                                .bg(t.surface_high())
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.on_surface_variant())
                                        .child("Loading…"),
                                ),
                        )
                    })
                    // Clean bottom-right Zoom pill (rotation now lives right beside Horizon in Crop tab!)
                    .child(
                        div()
                            .absolute()
                            .right(px(14.))
                            .bottom(px(14.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .h(px(44.))
                            .p(px(4.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .shadow(theme::floating_shadow())
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id("stage-zoom-out")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_darkroom_zoom(0.8, cx);
                                    }))
                                    .cursor_pointer()
                                    .w(px(36.))
                                    .h(px(36.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_high()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/zoom-out.svg", px(18.), t.on_surface())),
                            )
                            .child(
                                div()
                                    .id("stage-zoom-reset")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_darkroom_view(cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(36.))
                                    .px(px(12.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_high()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_surface())
                                    .child(format!("{:.0}%", zoom * 100.0)),
                            )
                            .child(
                                div()
                                    .id("stage-zoom-in")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_darkroom_zoom(1.25, cx);
                                    }))
                                    .cursor_pointer()
                                    .w(px(36.))
                                    .h(px(36.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_high()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/zoom-in.svg", px(18.), t.on_surface())),
                            ),
                    )
                    .when((self.mask_tool_active || has_mask) && !ai_busy, |el| {
                        let add_on = self.selection_mode == SelectionMode::Add;
                        let sub_on = self.selection_mode == SelectionMode::Subtract;
                        el.child(
                            div()
                                .absolute()
                                .left(px(14.))
                                .bottom(px(14.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(has_mask, |row| {
                                    row.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.))
                                            .shadow(theme::floating_shadow())
                                            .rounded_full()
                                            .child(
                                                div()
                                                    .id("ctx-erase-lead")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if !this.is_ai_busy() {
                                                            this.run_erase_object(cx);
                                                        }
                                                    }))
                                                    .cursor_pointer()
                                                    .h(px(42.))
                                                    .px(px(18.))
                                                    .rounded_l_full()
                                                    .rounded_r(px(6.))
                                                    .bg(t.primary())
                                                    .hover(|s| s.opacity(0.92))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(7.))
                                                    .child(icon(
                                                        "icons/sparkles.svg",
                                                        px(16.),
                                                        t.on_primary(),
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(14.))
                                                            .font_weight(FontWeight::EXTRA_BOLD)
                                                            .text_color(t.on_primary())
                                                            .child("Erase"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("ctx-erase-tail")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.erase_menu_open = !this.erase_menu_open;
                                                        cx.notify();
                                                    }))
                                                    .cursor_pointer()
                                                    .h(px(42.))
                                                    .w(px(36.))
                                                    .rounded_l(px(6.))
                                                    .rounded_r_full()
                                                    .bg(t.primary())
                                                    .hover(|s| s.opacity(0.92))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(icon(
                                                        "icons/chevron-down.svg",
                                                        px(14.),
                                                        t.on_primary(),
                                                    )),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .h(px(42.))
                                        .p(px(4.))
                                        .rounded_full()
                                        .bg(t.surface_high())
                                        .shadow(theme::floating_shadow())
                                        .flex()
                                        .items_center()
                                        .gap(px(3.))
                                        .child(
                                            div()
                                                .id("ctx-sel-add")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.selection_mode = SelectionMode::Add;
                                                    this.mask_tool_active = true;
                                                    cx.notify();
                                                }))
                                                .cursor_pointer()
                                                .h(px(34.))
                                                .px(px(14.))
                                                .rounded_full()
                                                .bg(if add_on {
                                                    t.primary_container()
                                                } else {
                                                    t.surface_high()
                                                })
                                                .hover(|s| {
                                                    if add_on {
                                                        s
                                                    } else {
                                                        s.bg(t.surface_highest())
                                                    }
                                                })
                                                .text_color(if add_on {
                                                    t.on_primary_container()
                                                } else {
                                                    t.on_surface()
                                                })
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .flex()
                                                .items_center()
                                                .child("Select +"),
                                        )
                                        .child(
                                            div()
                                                .id("ctx-sel-sub")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.selection_mode = SelectionMode::Subtract;
                                                    this.mask_tool_active = true;
                                                    cx.notify();
                                                }))
                                                .cursor_pointer()
                                                .h(px(34.))
                                                .px(px(14.))
                                                .rounded_full()
                                                .bg(if sub_on {
                                                    t.primary_container()
                                                } else {
                                                    t.surface_high()
                                                })
                                                .hover(|s| {
                                                    if sub_on {
                                                        s
                                                    } else {
                                                        s.bg(t.surface_highest())
                                                    }
                                                })
                                                .text_color(if sub_on {
                                                    t.on_primary_container()
                                                } else {
                                                    t.on_surface()
                                                })
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .flex()
                                                .items_center()
                                                .child("Select −"),
                                        )
                                        .when(has_mask, |bar| {
                                            bar.child(
                                                div()
                                                    .id("ctx-invert-btn")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.invert_active_mask(cx);
                                                    }))
                                                    .cursor_pointer()
                                                    .h(px(34.))
                                                    .px(px(14.))
                                                    .rounded_full()
                                                    .hover(|s| s.bg(t.surface_highest()))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(icon(
                                                        "icons/invert.svg",
                                                        px(15.),
                                                        t.on_surface(),
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(14.))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(t.on_surface())
                                                            .child("Invert"),
                                                    ),
                                            )
                                        }),
                                ),
                        )
                    })
                    .when(self.erase_menu_open, |el| {
                        el.child(
                            div()
                                .occlude()
                                .absolute()
                                .left(px(14.))
                                .bottom(px(64.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .p(px(7.))
                                .rounded(px(18.))
                                .bg(t.surface_high())
                                .shadow(theme::floating_shadow())
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .id("ctx-deglare-opt")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_ai_edit(AiEditKind::DeGlare, None, cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon("icons/glare.svg", px(16.), t.on_surface()))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child("De-glare in mask"),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("ctx-deshadow-opt")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_ai_edit(AiEditKind::DeShadow, None, cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon("icons/deshadow.svg", px(16.), t.on_surface()))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child("De-shadow in mask"),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("ctx-ailight-opt")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_ai_edit(AiEditKind::AiLight, None, cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon("icons/sparkles.svg", px(16.), t.on_surface()))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child("AI Light in mask"),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("ctx-refine-opt")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_ai_edit(AiEditKind::AiRefine, None, cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon("icons/detail.svg", px(16.), t.on_surface()))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child("Refine in mask"),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("ctx-unblur-opt")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_local_unblur(cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon("icons/detail.svg", px(16.), t.on_surface()))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child("Unblur masked area"),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("ctx-toggle-tint")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_mask_overlay = !this.show_mask_overlay;
                                            this.erase_menu_open = false;
                                            this.schedule_darkroom_render(cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon(
                                            "icons/mask.svg",
                                            px(16.),
                                            t.on_surface_variant(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child(if self.show_mask_overlay {
                                                    "Hide mask overlay"
                                                } else {
                                                    "Show mask overlay"
                                                }),
                                        ),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn crop_corner_handle(
        &self,
        t: Theme,
        handle: CropHandle,
        id: &'static str,
        right: bool,
        bottom: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut h = div()
            .id(id)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin_crop_drag(
                        handle,
                        f32::from(ev.position.x),
                        f32::from(ev.position.y),
                        cx,
                    );
                }),
            )
            .cursor_pointer()
            .absolute()
            .w(px(28.))
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(14.))
                    .h(px(14.))
                    .rounded_full()
                    .bg(t.primary())
                    .border_2()
                    .border_color(t.on_primary())
                    .shadow(theme::floating_shadow()),
            );
        h = if right { h.right(px(-14.)) } else { h.left(px(-14.)) };
        h = if bottom { h.bottom(px(-14.)) } else { h.top(px(-14.)) };
        h
    }

    fn crop_edge_handle(
        &self,
        handle: CropHandle,
        id: &'static str,
        horizontal: bool,
        end: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut e = div()
            .id(id)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin_crop_drag(
                        handle,
                        f32::from(ev.position.x),
                        f32::from(ev.position.y),
                        cx,
                    );
                }),
            )
            .absolute();
        if horizontal {
            e = e.left(px(16.)).right(px(16.)).h(px(16.)).cursor_ns_resize();
            if end {
                e.bottom(px(-8.))
            } else {
                e.top(px(-8.))
            }
        } else {
            e = e.top(px(16.)).bottom(px(16.)).w(px(16.)).cursor_ew_resize();
            if end {
                e.right(px(-8.))
            } else {
                e.left(px(-8.))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn m3e_toggle_btn(
        &self,
        t: Theme,
        id: SharedString,
        icon_path: &'static str,
        label: String,
        active: bool,
        on_click: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let busy = self.is_ai_busy();
        div()
            .id(id)
            .on_click(cx.listener(move |this, ev, window, cx| {
                if !this.is_ai_busy() {
                    on_click(this, ev, window, cx);
                }
            }))
            .when(!busy, |s| {
                s.cursor_pointer().hover(|h| {
                    if active {
                        h.opacity(0.92)
                    } else {
                        h.bg(t.surface_highest())
                    }
                })
            })
            .flex_1()
            .h(px(44.))
            .px(px(14.))
            // Authentic M3E Expressive shape morph: squircle when unselected -> full pill when selected!
            .rounded(px(if active { 22. } else { 14. }))
            .bg(if active { t.primary() } else { t.surface_high() })
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(icon(
                if active { "icons/check.svg" } else { icon_path },
                px(17.),
                if active { t.on_primary() } else { t.on_surface_variant() },
            ))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if active { t.on_primary() } else { t.on_surface() })
                    .truncate()
                    .child(label),
            )
    }

    fn render_tone_panel(
        &self,
        t: Theme,
        photo_idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let photo = &self.photos[photo_idx];
        let tone = &photo.recipe.tone;
        let has_mask = photo.recipe.active_mask.is_some();
        let mask_on = self.mask_tool_active || has_mask;
        let busy = self.is_ai_busy();
        let ai_layers: Vec<(usize, atelje_core::AiEditLayer)> = photo
            .recipe
            .active_ai_layers()
            .into_iter()
            .cloned()
            .enumerate()
            .collect();
        let has_layer = |k: AiEditKind| {
            ai_layers
                .iter()
                .any(|(_, a)| a.kind == k && a.strength > 0.005)
        };
        let autofix_on = self.is_auto_fix_applied(photo_idx);
        let deglare_on = has_layer(AiEditKind::DeGlare);
        let deshadow_on = has_layer(AiEditKind::DeShadow);
        let ailight_on = has_layer(AiEditKind::AiLight);
        let airefine_on = has_layer(AiEditKind::AiRefine);
        let doc_mode = photo.recipe.crop_doc.doc_scan;
        let has_doc_issue = photo
            .issues
            .iter()
            .any(|iss| matches!(iss.kind, atelje_core::IssueKind::DocumentScan));
        let detected_issues: Vec<(usize, String, String, bool)> = photo
            .issues
            .iter()
            .enumerate()
            .map(|(i, iss)| {
                (
                    i,
                    iss.label.clone(),
                    iss.detail.clone(),
                    self.is_issue_applied(photo_idx, i),
                )
            })
            .collect();
        let prompt_placeholder = if has_mask {
            "Prompt in mask…"
        } else {
            "Prompt edit…"
        };
        let prompt_ready = !self.ai_prompt_text.trim().is_empty() && !busy;

        let mut ai_faders: Vec<AnyElement> = Vec::with_capacity(ai_layers.len());
        for (layer_idx, layer) in ai_layers {
            ai_faders.push(
                self.render_fader(
                    t,
                    FaderKind::AiLayerStrength(layer_idx),
                    "icons/sparkles.svg",
                    layer.label,
                    format!("{:.0}%", layer.strength * 100.0),
                    layer.strength.clamp(0.0, 1.0),
                    true,
                    cx,
                )
                .into_any_element(),
            );
        }

        div()
            .id("tone-panel-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when(busy, |el| el.opacity(0.42))
            // Transparent Auto Fix + visible detected issue chips BEFORE clicking + Local AI tools
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(self.m3e_toggle_btn(
                        t,
                        "ai-autofix".into(),
                        "icons/sparkles.svg",
                        "Auto Fix".into(),
                        autofix_on,
                        |this, _, _, cx| {
                            this.toggle_ai_studio_tool(AiEditKind::AutoFix, cx);
                        },
                        cx,
                    ))
                    .when(!detected_issues.is_empty(), |col| {
                        col.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(detected_issues.into_iter().map(
                                    |(idx, label, detail, applied)| {
                                        div()
                                            .id(SharedString::from(format!("issue-chip-{idx}")))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.is_ai_busy() {
                                                    this.apply_issue_fix(idx, cx);
                                                }
                                            }))
                                            .when(!busy, |s| {
                                                s.cursor_pointer().hover(|h| {
                                                    if applied {
                                                        h.opacity(0.92)
                                                    } else {
                                                        h.bg(t.surface_highest())
                                                    }
                                                })
                                            })
                                            .h(px(30.))
                                            .px(px(11.))
                                            .rounded_full()
                                            .bg(if applied {
                                                t.primary_container()
                                            } else {
                                                t.surface_high()
                                            })
                                            .text_color(if applied {
                                                t.on_primary_container()
                                            } else {
                                                t.on_surface_variant()
                                            })
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(label)
                                            .child(
                                                div()
                                                    .opacity(0.75)
                                                    .child(detail),
                                            )
                                    },
                                )),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.m3e_toggle_btn(
                                t,
                                "ai-deglare".into(),
                                "icons/glare.svg",
                                "De-glare".into(),
                                deglare_on,
                                |this, _, _, cx| {
                                    this.toggle_ai_studio_tool(AiEditKind::DeGlare, cx);
                                },
                                cx,
                            ))
                            .child(self.m3e_toggle_btn(
                                t,
                                "ai-deshadow".into(),
                                "icons/deshadow.svg",
                                "De-shadow".into(),
                                deshadow_on,
                                |this, _, _, cx| {
                                    this.toggle_ai_studio_tool(AiEditKind::DeShadow, cx);
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.m3e_toggle_btn(
                                t,
                                "ai-light".into(),
                                "icons/sparkles.svg",
                                "AI Light".into(),
                                ailight_on,
                                |this, _, _, cx| {
                                    this.toggle_ai_studio_tool(AiEditKind::AiLight, cx);
                                },
                                cx,
                            ))
                            .child(self.m3e_toggle_btn(
                                t,
                                "ai-refine".into(),
                                "icons/detail.svg",
                                "Refine".into(),
                                airefine_on,
                                |this, _, _, cx| {
                                    this.toggle_ai_studio_tool(AiEditKind::AiRefine, cx);
                                },
                                cx,
                            )),
                    )
                    .child(self.m3e_toggle_btn(
                        t,
                        "ai-erase-select".into(),
                        "icons/mask.svg",
                        "Select / Erase".into(),
                        mask_on,
                        |this, _, _, cx| {
                            if this.is_ai_busy() {
                                return;
                            }
                            if this
                                .darkroom_photo_idx
                                .and_then(|i| this.photos.get(i))
                                .is_some_and(|p| p.recipe.active_mask.is_some())
                            {
                                this.clear_active_mask(cx);
                            } else {
                                this.mask_tool_active = !this.mask_tool_active;
                                this.selection_mode = SelectionMode::Add;
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                    // Natural-language Fibo 2.0 prompt pill (supports mask & UTF-8 typing)
                    .child(
                        div()
                            .id("ai-prompt-pill")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    if !this.is_ai_busy() {
                                        this.ai_prompt_focused = true;
                                        cx.notify();
                                    }
                                }),
                            )
                            .when(!busy, |s| s.cursor_text())
                            .h(px(44.))
                            .pl(px(14.))
                            .pr(px(5.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .border_2()
                            .border_color(if self.ai_prompt_focused && !busy {
                                t.primary()
                            } else {
                                t.surface_high()
                            })
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if self.ai_prompt_text.is_empty() {
                                        t.on_surface_variant()
                                    } else {
                                        t.on_surface()
                                    })
                                    .truncate()
                                    .child(if self.ai_prompt_text.is_empty() {
                                        if self.ai_prompt_focused {
                                            "|".to_string()
                                        } else {
                                            prompt_placeholder.to_string()
                                        }
                                    } else if self.ai_prompt_focused {
                                        format!("{}|", self.ai_prompt_text)
                                    } else {
                                        self.ai_prompt_text.clone()
                                    }),
                            )
                            .child(
                                div()
                                    .id("ai-prompt-run")
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_ai_prompt(cx);
                                    }))
                                    .when(prompt_ready, |s| s.cursor_pointer().hover(|h| h.opacity(0.9)))
                                    .w(px(32.))
                                    .h(px(32.))
                                    .rounded_full()
                                    .bg(if prompt_ready {
                                        t.primary()
                                    } else {
                                        t.surface_highest()
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(
                                        "icons/arrow-right.svg",
                                        px(15.),
                                        if prompt_ready {
                                            t.on_primary()
                                        } else {
                                            t.on_surface_variant()
                                        },
                                    )),
                            ),
                    ),
            )
            // Independent strength slider for each stacked AI layer
            .children(ai_faders)
            // Subtle divider
            .child(div().w_full().h(px(1.)).bg(t.surface_high()))
            // Authentic M3E Sliders directly on Side Sheet (no nested cards!)
            .child(self.render_fader(
                t,
                FaderKind::Shadows,
                "icons/shadows.svg",
                "Shadows",
                format!("{:+.0}", tone.shadows),
                (tone.shadows + 100.0) / 200.0,
                tone.shadows.abs() > 0.5,
                cx,
            ))
            .child(self.render_fader(
                t,
                FaderKind::Highlights,
                "icons/highlights.svg",
                "Highlights",
                format!("{:+.0}", tone.highlights),
                (tone.highlights + 100.0) / 200.0,
                tone.highlights.abs() > 0.5,
                cx,
            ))
            .child(self.render_fader(
                t,
                FaderKind::Dehaze,
                "icons/dehaze.svg",
                "Dehaze",
                format!("{:.0}", tone.dehaze),
                tone.dehaze / 100.0,
                tone.dehaze > 0.5,
                cx,
            ))
            .child(self.render_fader(
                t,
                FaderKind::Denoise,
                "icons/denoise.svg",
                "Denoise",
                format!("{:.0}", tone.denoise),
                tone.denoise / 100.0,
                tone.denoise > 0.5,
                cx,
            ))
            .child(self.render_fader(
                t,
                FaderKind::Detail,
                "icons/detail.svg",
                "Detail",
                format!("{:.0}", tone.detail),
                tone.detail / 100.0,
                tone.detail > 0.5,
                cx,
            ))
            .child(self.render_fader(
                t,
                FaderKind::Vibrance,
                "icons/vibrance.svg",
                "Vibrance",
                format!("{:+.0}", tone.vibrance),
                (tone.vibrance + 100.0) / 200.0,
                tone.vibrance.abs() > 0.5,
                cx,
            ))
            // Contextual Document Scan quick actions (Color & B&W)
            .when(has_doc_issue, |col| {
                col.child(div().w_full().h(px(1.)).bg(t.surface_high()))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.m3e_toggle_btn(
                                t,
                                "assist-doc-color".into(),
                                "icons/document.svg",
                                "Scan Color".into(),
                                doc_mode == DocScanMode::Color,
                                |this, _, _, cx| this.toggle_doc_scan(DocScanMode::Color, cx),
                                cx,
                            ))
                            .child(self.m3e_toggle_btn(
                                t,
                                "assist-doc-bw".into(),
                                "icons/document.svg",
                                "Scan B&W".into(),
                                doc_mode == DocScanMode::BlackWhite,
                                |this, _, _, cx| this.toggle_doc_scan(DocScanMode::BlackWhite, cx),
                                cx,
                            )),
                    )
            })
    }

    fn render_color_pick_panel(
        &self,
        t: Theme,
        photo_idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cp = &self.photos[photo_idx].recipe.color_pick;
        let colors = cp.picked_colors.clone();
        let active = !colors.is_empty();
        let rad_norm = ((cp.sample_radius as f32 - 4.0) / 36.0).clamp(0.0, 1.0);
        let tol_norm = ((cp.tolerance - 0.03) / 0.19).clamp(0.0, 1.0);

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.render_fader(
                t,
                FaderKind::ColorRadius,
                "icons/pipette.svg",
                "Picker Radius",
                format!("{} px", cp.sample_radius),
                rad_norm,
                cp.sample_radius != 14,
                cx,
            ))
            .child(self.render_fader(
                t,
                FaderKind::ColorTolerance,
                "icons/vibrance.svg",
                "Color Range",
                format!("{:.0}%", tol_norm * 100.0),
                tol_norm,
                active,
                cx,
            ))
            .when(active, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(colors.into_iter().enumerate().map(|(i, c)| {
                            div()
                                .id(SharedString::from(format!("picked-c-{i}")))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let list =
                                        &mut this.photos[photo_idx].recipe.color_pick.picked_colors;
                                    if i < list.len() {
                                        list.remove(i);
                                    }
                                    this.schedule_darkroom_render(cx);
                                }))
                                .cursor_pointer()
                                .h(px(38.))
                                .px(px(12.))
                                .rounded_full()
                                .bg(t.surface_high())
                                .hover(|s| s.bg(t.surface_highest()))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .w(px(18.))
                                        .h(px(18.))
                                        .rounded_full()
                                        .bg(theme::hex(c.to_u32())),
                                )
                                .child(icon("icons/x.svg", px(14.), t.on_surface_variant()))
                        })),
                )
                .child(
                    div()
                        .id("clear-picked-colors")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.photos[photo_idx]
                                .recipe
                                .color_pick
                                .picked_colors
                                .clear();
                            this.schedule_darkroom_render(cx);
                        }))
                        .cursor_pointer()
                        .h(px(44.))
                        .px(px(18.))
                        .rounded_full()
                        .bg(t.error_container())
                        .text_color(t.on_error_container())
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child("Clear"),
                )
            })
    }

    fn render_double_exp_panel(
        &self,
        t: Theme,
        photo_idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let de = &self.photos[photo_idx].recipe.double_exp;
        let has_ov = de.overlay_path.is_some();
        let blend_label = de.blend.label();
        let opacity = de.opacity;

        let pick_indices: Vec<usize> = self
            .stacks
            .iter()
            .map(|s| s.best_idx)
            .filter(|&i| i != photo_idx)
            .take(24)
            .collect();
        let pick_rows: Vec<Vec<usize>> = pick_indices.chunks(3).map(|c| c.to_vec()).collect();

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .id("double-exp-blend")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let b = this.photos[photo_idx].recipe.double_exp.blend;
                        this.photos[photo_idx].recipe.double_exp.blend = b.next();
                        this.schedule_darkroom_render(cx);
                    }))
                    .cursor_pointer()
                    .h(px(46.))
                    .px(px(16.))
                    .rounded(px(16.))
                    .bg(t.surface_high())
                    .hover(|s| s.bg(t.surface_highest()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(icon("icons/blend.svg", px(18.), t.on_surface_variant()))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_surface())
                                    .child("Blend"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.primary())
                            .child(blend_label),
                    ),
            )
            .child(self.render_fader(
                t,
                FaderKind::DoubleOpacity,
                "icons/layers.svg",
                "Opacity",
                format!("{:.0}%", opacity * 100.0),
                opacity,
                has_ov,
                cx,
            ))
            .when(has_ov, |el| {
                el.child(
                    div()
                        .id("clear-double-exp")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.photos[photo_idx].recipe.double_exp.overlay_path = None;
                            this.schedule_darkroom_render(cx);
                        }))
                        .cursor_pointer()
                        .h(px(44.))
                        .px(px(18.))
                        .rounded_full()
                        .bg(t.error_container())
                        .text_color(t.on_error_container())
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child("Clear"),
                )
            })
            .child(
                div()
                    .id("double-exp-picker")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(pick_rows.into_iter().enumerate().map(|(r, row)| {
                        div()
                            .id(SharedString::from(format!("de-row-{r}")))
                            .flex()
                            .flex_shrink_0()
                            .gap(px(8.))
                            .children(row.into_iter().map(|idx| {
                                let p = &self.photos[idx];
                                let selected = de.overlay_path.as_ref() == Some(&p.path);
                                let p_path = p.path.clone();
                                let thumb = self.thumbs.get(&idx).cloned();
                                // Concentric M3E media selection: outer r=18 = inner r=15 + pad 3, plus ✓ badge!
                                let mut item = div()
                                    .id(SharedString::from(format!("de-pick-{idx}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.photos[photo_idx].recipe.double_exp.overlay_path =
                                            Some(p_path.clone());
                                        this.schedule_darkroom_render(cx);
                                    }))
                                    .cursor_pointer()
                                    .relative()
                                    .w(px(94.))
                                    .h(px(94.))
                                    .rounded(px(18.))
                                    .p(px(if selected { 3. } else { 0. }))
                                    .bg(if selected {
                                        t.primary()
                                    } else {
                                        t.surface_high()
                                    });
                                if let Some(im) = thumb {
                                    item = item.child(
                                        img(im)
                                            .size_full()
                                            .rounded(px(if selected { 15. } else { 18. }))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                }
                                if selected {
                                    item = item.child(
                                        div()
                                            .absolute()
                                            .top(px(7.))
                                            .right(px(7.))
                                            .w(px(24.))
                                            .h(px(24.))
                                            .rounded_full()
                                            .bg(t.primary())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon("icons/check.svg", px(14.), t.on_primary())),
                                    );
                                }
                                item
                            }))
                    })),
            )
    }

    fn render_crop_doc_panel(
        &self,
        t: Theme,
        photo_idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cd = &self.photos[photo_idx].recipe.crop_doc;
        let rot = cd.rotation_deg;
        let doc_mode = cd.doc_scan;
        let has_crop = cd.has_crop();

        let ratios: [(&str, Option<f32>); 5] = [
            ("Free", None),
            ("1:1", Some(1.0)),
            ("4:3", Some(4.0 / 3.0)),
            ("3:2", Some(1.5)),
            ("16:9", Some(16.0 / 9.0)),
        ];

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(18.))
            // 1. Crop aspect presets
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_surface())
                                    .child("Crop"),
                            )
                            .when(has_crop, |row| {
                                row.child(
                                    div()
                                        .id("crop-reset-btn")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.set_crop_aspect(None, cx);
                                        }))
                                        .cursor_pointer()
                                        .w(px(30.))
                                        .h(px(30.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_high()))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(
                                            "icons/reset.svg",
                                            px(16.),
                                            t.on_surface_variant(),
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .children(ratios.into_iter().enumerate().map(|(i, (lbl, r))| {
                                let on = r.is_none() && !has_crop;
                                let mut b = div()
                                    .id(SharedString::from(format!("crop-ratio-{i}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_crop_aspect(r, cx);
                                    }))
                                    .cursor_pointer()
                                    .flex_1()
                                    .h(px(42.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD);
                                b = if on {
                                    b.rounded_full()
                                        .bg(t.primary())
                                        .text_color(t.on_primary())
                                } else {
                                    let e = b
                                        .bg(t.surface_high())
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .text_color(t.on_surface_variant());
                                    if i == 0 {
                                        e.rounded_l(px(21.)).rounded_r(px(8.))
                                    } else if i == 4 {
                                        e.rounded_l(px(8.)).rounded_r(px(21.))
                                    } else {
                                        e.rounded(px(8.))
                                    }
                                };
                                b.child(lbl)
                            })),
                    ),
            )
            .child(div().w_full().h(px(1.)).bg(t.surface_high()))
            // 2. Horizon + 90° L / 90° R together in one cohesive Rotate group!
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(self.render_fader(
                        t,
                        FaderKind::Rotation,
                        "icons/straighten.svg",
                        "Horizon",
                        format!("{:+.1}°", rot),
                        (rot + 15.0) / 30.0,
                        rot.abs() >= 0.05,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(3.))
                            .child(
                                div()
                                    .id("crop-rot-left")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rotate_darkroom_90(-1, cx);
                                    }))
                                    .cursor_pointer()
                                    .flex_1()
                                    .h(px(44.))
                                    .rounded_l_full()
                                    .rounded_r(px(8.))
                                    .bg(t.surface_high())
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(8.))
                                    .child(icon("icons/rotate-ccw.svg", px(18.), t.on_surface()))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.on_surface())
                                            .child("90° L"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("crop-rot-right")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rotate_darkroom_90(1, cx);
                                    }))
                                    .cursor_pointer()
                                    .flex_1()
                                    .h(px(44.))
                                    .rounded_l(px(8.))
                                    .rounded_r_full()
                                    .bg(t.surface_high())
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(8.))
                                    .child(icon("icons/rotate-cw.svg", px(18.), t.on_surface()))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.on_surface())
                                            .child("90° R"),
                                    ),
                            ),
                    ),
            )
            .child(div().w_full().h(px(1.)).bg(t.surface_high()))
            // 3. Document Scan: clean 2-option M3E connected toggle (Color | B&W, click active to turn off)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("icons/document.svg", px(18.), t.on_surface_variant()))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_surface())
                                    .child("Scan Document"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.m3e_toggle_btn(
                                t,
                                "doc-Color".into(),
                                "icons/document.svg",
                                "Color".into(),
                                doc_mode == DocScanMode::Color,
                                |this, _, _, cx| this.toggle_doc_scan(DocScanMode::Color, cx),
                                cx,
                            ))
                            .child(self.m3e_toggle_btn(
                                t,
                                "doc-BlackWhite".into(),
                                "icons/document.svg",
                                "B&W".into(),
                                doc_mode == DocScanMode::BlackWhite,
                                |this, _, _, cx| this.toggle_doc_scan(DocScanMode::BlackWhite, cx),
                                cx,
                            )),
                    ),
            )
    }

    // === AUTHENTIC MATERIAL 3 EXPRESSIVE SLIDER (THEME-NATIVE, NO NESTED CARD, NO NESTED CIRCLE) ===
    #[allow(clippy::too_many_arguments)]
    fn render_fader(
        &self,
        t: Theme,
        kind: FaderKind,
        icon_path: &'static str,
        label: impl Into<SharedString>,
        value_text: String,
        norm: f32,
        active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = label.into();
        let pct = norm.clamp(0.0, 1.0);
        let track_origin_x = 32.0f32; // 14px window padding + 18px Side Sheet padding
        let track_w = 300.0f32; // 336px Side Sheet - 36px horizontal padding
        let bipolar = is_bipolar_fader(kind);

        let (fill_left, fill_w) = if bipolar {
            if pct >= 0.5 {
                (0.5, pct - 0.5)
            } else {
                (pct, 0.5 - pct)
            }
        } else {
            (0.0, pct)
        };
        let handle_x = (pct * track_w - 5.0).clamp(0.0, track_w - 10.0);

        let busy = self.is_ai_busy();
        div()
            .id(SharedString::from(format!("fader-{kind:?}")))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(!busy, |s| s.cursor_ew_resize())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if this.is_ai_busy() {
                        return;
                    }
                    if ev.click_count >= 2 {
                        this.reset_fader(kind, cx);
                        return;
                    }
                    this.dragging_fader = Some(kind);
                    let x = (f32::from(ev.position.x) - track_origin_x).clamp(0.0, track_w);
                    this.set_fader_normalized(kind, x / track_w, true, cx);
                }),
            )
            // Top label + value + borderless transparent M3E standard icon button ↺
            .child(
                div()
                    .w_full()
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(icon(
                                icon_path,
                                px(18.),
                                if active {
                                    t.primary()
                                } else {
                                    t.on_surface_variant()
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_surface())
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if active {
                                        t.primary()
                                    } else {
                                        t.on_surface_variant()
                                    })
                                    .child(value_text),
                            )
                            .when(active, |row| {
                                row.child(
                                    div()
                                        .id(SharedString::from(format!("fader-reset-{kind:?}")))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.reset_fader(kind, cx);
                                        }))
                                        .cursor_pointer()
                                        .w(px(26.))
                                        .h(px(26.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_high()))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(
                                            "icons/reset.svg",
                                            px(15.),
                                            t.on_surface_variant(),
                                        )),
                                )
                            }),
                    ),
            )
            // Real Material 3 Expressive slider track + tall vertical pill handle
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(26.))
                    .flex()
                    .items_center()
                    // Inactive M3E pill track
                    .child(
                        div()
                            .w_full()
                            .h(px(14.))
                            .rounded_full()
                            .bg(t.surface_high()),
                    )
                    // Subtle center-zero dot underneath the active fill (cleanly covered when dragged, zero bite-mark!)
                    .when(bipolar && !active, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(11.))
                                .left(px(track_w * 0.5 - 2.0))
                                .w(px(4.))
                                .h(px(4.))
                                .rounded_full()
                                .bg(t.on_surface_variant()),
                        )
                    })
                    // Active theme-primary rounded pill segment
                    .when(fill_w > 0.004, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(6.))
                                .left(relative(fill_left))
                                .w(relative(fill_w))
                                .h(px(14.))
                                .rounded_full()
                                .bg(if active {
                                    t.primary()
                                } else {
                                    t.surface_highest()
                                }),
                        )
                    })
                    // Signature M3E vertical pill handle with crisp surface_low gap
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(handle_x))
                            .w(px(10.))
                            .h(px(26.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(4.))
                                    .h(px(24.))
                                    .rounded_full()
                                    .bg(if active {
                                        t.primary()
                                    } else {
                                        t.on_surface_variant()
                                    }),
                            ),
                    ),
            )
    }

    fn render_save_dropdown(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let is_cloud = self.source_kind == SourceKind::GooglePhotos;
        div()
            .id("save-menu-backdrop")
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.save_menu_open = false;
                    cx.notify();
                }),
            )
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("save-menu-dropdown")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .absolute()
                    .top(px(58.))
                    .right(px(62.))
                    .w(px(250.))
                    .p(px(8.))
                    .rounded(px(20.))
                    .bg(t.surface_high())
                    .shadow(theme::dialog_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("save-opt-replace")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_darkroom_photo(false, cx);
                            }))
                            .cursor_pointer()
                            .px(px(14.))
                            .py(px(10.))
                            .rounded(px(14.))
                            .hover(|s| s.bg(t.surface_highest()))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(icon("icons/save.svg", px(17.), t.primary()))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.on_surface())
                                            .child(if is_cloud {
                                                "Save & replace in Cloud"
                                            } else {
                                                "Save (overwrite original)"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(t.on_surface_variant())
                                            .child("Preserves EXIF & timestamp"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("save-opt-copy")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_darkroom_photo(true, cx);
                            }))
                            .cursor_pointer()
                            .px(px(14.))
                            .py(px(10.))
                            .rounded(px(14.))
                            .hover(|s| s.bg(t.surface_highest()))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(icon("icons/export.svg", px(17.), theme::hex(0x72CE9C)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.on_surface())
                                            .child("Save copy"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(t.on_surface_variant())
                                            .child(if is_cloud {
                                                "Uploads copy into album"
                                            } else {
                                                "Saves alongside original"
                                            }),
                                    ),
                            ),
                    ),
            )
    }

    fn render_split_compare(
        &self,
        t: Theme,
        viewport_w: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let before = self.darkroom_original.clone();
        let after = self.darkroom_edited.clone().or_else(|| before.clone());
        let pos = self.split_pos.clamp(0.05, 0.95);
        let stage_w = (viewport_w - 28.0).max(200.0);

        div()
            .size_full()
            .px(px(14.))
            .pb(px(14.))
            .child(
                div()
                    .id("split-compare-stage")
                    .relative()
                    .size_full()
                    .rounded(px(20.))
                    .overflow_hidden()
                    .bg(t.surface_container())
                    .cursor_ew_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            this.dragging_split = true;
                            let w = (f32::from(window.viewport_size().width) - 28.0).max(200.0);
                            this.split_pos =
                                ((f32::from(ev.position.x) - 14.0) / w).clamp(0.05, 0.95);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                        if this.dragging_split {
                            let w = (f32::from(window.viewport_size().width) - 28.0).max(200.0);
                            this.split_pos =
                                ((f32::from(ev.position.x) - 14.0) / w).clamp(0.05, 0.95);
                            cx.notify();
                        }
                    }))
                    .when_some(after, |el, im| {
                        el.child(img(im).size_full().object_fit(ObjectFit::Contain))
                    })
                    .when_some(before, |el, im| {
                        el.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left_0()
                                .w(relative(pos))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w(px(stage_w))
                                        .h_full()
                                        .child(img(im).size_full().object_fit(ObjectFit::Contain)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(relative(pos))
                            .w(px(3.))
                            .bg(t.primary())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(34.))
                                    .h(px(48.))
                                    .rounded_full()
                                    .bg(t.primary())
                                    .text_color(t.on_primary())
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .shadow(theme::floating_shadow())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child("↔"),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(14.))
                            .left(px(14.))
                            .h(px(32.))
                            .px(px(14.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .text_color(t.on_surface())
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .child("Before"),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(14.))
                            .right(px(14.))
                            .h(px(32.))
                            .px(px(14.))
                            .rounded_full()
                            .bg(t.tertiary_container())
                            .text_color(t.on_tertiary_container())
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .child("After"),
                    ),
            )
    }

    // === VISUAL ALBUM PICKER POPOVER (OCCLUDED, M3E TONAL CARDS) ===
    fn render_source_popover(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let adb_rows: Vec<(String, String, String)> = self
            .adb_devices
            .iter()
            .flat_map(|dev| {
                dev.albums
                    .iter()
                    .take(4)
                    .map(|alb| (dev.serial.clone(), dev.model.clone(), alb.clone()))
            })
            .collect();
        let recent_rows: Vec<(usize, String, std::path::PathBuf)> = self
            .config
            .recent_folders
            .iter()
            .take(4)
            .enumerate()
            .map(|(i, folder)| {
                let name = folder
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Folder")
                    .to_string();
                (i, name, folder.clone())
            })
            .collect();
        let gphotos_albums = self.gphotos_albums.clone();
        let gphotos_connected = self.gphotos_client.is_some();
        let gphotos_connecting = self.gphotos_connecting;
        let gphotos_account = self
            .gphotos_client
            .as_ref()
            .map(|c| c.account().to_string())
            .unwrap_or_default();
        let gphotos_error = self.gphotos_error.clone();

        let album_pairs: Vec<Vec<(usize, atelje_core::GPhotosAlbum)>> = gphotos_albums
            .into_iter()
            .enumerate()
            .collect::<Vec<_>>()
            .chunks(2)
            .map(|c| c.to_vec())
            .collect();

        let pic_pairs: Vec<Vec<(usize, atelje_core::SubfolderEntry)>> = self
            .pictures_subfolders
            .iter()
            .take(6)
            .cloned()
            .enumerate()
            .collect::<Vec<_>>()
            .chunks(2)
            .map(|c| c.to_vec())
            .collect();

        div()
            .id("source-popover-backdrop")
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.source_menu_open = false;
                    cx.notify();
                }),
            )
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .absolute()
            .inset_0()
            .bg(theme::hex_alpha(0x09090B, 0x60))
            .child(
                div()
                    .id("source-popover")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .absolute()
                    .top(px(68.))
                    .left(px(16.))
                    .w(px(600.))
                    .p(px(20.))
                    .rounded(px(26.))
                    .bg(t.surface_low())
                    .shadow(theme::dialog_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("pop-open-pictures")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_pictures_root(cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(42.))
                                    .px(px(16.))
                                    .rounded_full()
                                    .bg(t.primary())
                                    .text_color(t.on_primary())
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(icon("icons/folder.svg", px(16.), t.on_primary()))
                                    .child("Pictures"),
                            )
                            .child(
                                div()
                                    .id("pop-open-folder")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_local_folder(cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(42.))
                                    .px(px(15.))
                                    .rounded_full()
                                    .bg(t.surface_high())
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .text_color(t.on_surface())
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .flex()
                                    .items_center()
                                    .child("Browse…"),
                            )
                            .when(!gphotos_connected, |el| {
                                let label = if gphotos_connecting {
                                    "Connecting…"
                                } else if gphotos_error.is_some() {
                                    "Retry Cloud"
                                } else {
                                    "Google Photos"
                                };
                                el.child(
                                    div()
                                        .id("pop-connect-gphotos")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.connect_google_photos(cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(42.))
                                        .px(px(15.))
                                        .rounded_full()
                                        .bg(t.surface_high())
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(icon(
                                            "icons/cloud.svg",
                                            px(16.),
                                            theme::hex(0x79B7F2),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child(label),
                                        ),
                                )
                            })
                            .when(gphotos_connected, |el| {
                                el.child(
                                    div()
                                        .h(px(42.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .bg(t.surface_container())
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(icon(
                                            "icons/cloud.svg",
                                            px(16.),
                                            theme::hex(0x79B7F2),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.on_surface_variant())
                                                .truncate()
                                                .child(gphotos_account),
                                        ),
                                )
                            })
                            .when(self.adb_devices.is_empty(), |el| {
                                el.child(
                                    div()
                                        .ml_auto()
                                        .h(px(42.))
                                        .w(px(42.))
                                        .rounded_full()
                                        .bg(t.surface_container())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(0.5)
                                        .child(icon(
                                            "icons/phone.svg",
                                            px(17.),
                                            t.on_surface_variant(),
                                        )),
                                )
                            }),
                    )
                    .when(!adb_rows.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(7.))
                                .children(adb_rows.into_iter().map(|(serial, _model, alb)| {
                                    let s = serial.clone();
                                    let a = alb.clone();
                                    div()
                                        .id(SharedString::from(format!("adb-{serial}-{alb}")))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_adb_album(s.clone(), a.clone(), cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(38.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .bg(t.surface_high())
                                        .hover(|st| st.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(icon(
                                            "icons/phone.svg",
                                            px(16.),
                                            theme::hex(0x72CE9C),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child(alb),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .id("gphotos-album-scroll")
                            .max_h(px(470.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .when(!pic_pairs.is_empty(), |col| {
                                col.children(pic_pairs.into_iter().enumerate().map(|(r, pair)| {
                                    let single = pair.len() == 1;
                                    div()
                                        .id(SharedString::from(format!("pic-row-{r}")))
                                        .flex()
                                        .gap(px(10.))
                                        .w_full()
                                        .children(pair.into_iter().map(|(i, sub)| {
                                            let cover = self.pictures_covers.get(&sub.path).cloned();
                                            let path = sub.path.clone();
                                            let active =
                                                self.current_folder.as_ref() == Some(&sub.path);
                                            self.render_folder_card(
                                                t,
                                                SharedString::from(format!("pic-sub-{i}")),
                                                "icons/folder.svg",
                                                sub.name,
                                                sub.photo_count.to_string(),
                                                cover,
                                                active,
                                                move |this, _, _, cx| {
                                                    this.load_folder(
                                                        path.clone(),
                                                        SourceKind::LocalFolder,
                                                        cx,
                                                    );
                                                },
                                                cx,
                                            )
                                        }))
                                        .when(single, |row| row.child(div().flex_1().min_w_0()))
                                }))
                            })
                            .when(gphotos_connected, |col| {
                                col.children(album_pairs.into_iter().enumerate().map(|(r, pair)| {
                                    let single = pair.len() == 1;
                                    div()
                                        .id(SharedString::from(format!("gp-row-{r}")))
                                        .flex()
                                        .gap(px(10.))
                                        .w_full()
                                        .children(pair.into_iter().map(|(i, alb)| {
                                            let cover =
                                                self.gphotos_covers.get(&alb.media_key).cloned();
                                            let active = self.album_name == alb.title
                                                && self.source_kind == SourceKind::GooglePhotos;
                                            let alb_clone = alb.clone();
                                            self.render_folder_card(
                                                t,
                                                SharedString::from(format!("gp-alb-{i}")),
                                                "icons/cloud.svg",
                                                alb.title,
                                                alb.item_count.to_string(),
                                                cover,
                                                active,
                                                move |this, _, _, cx| {
                                                    this.open_gphotos_album(alb_clone.clone(), cx);
                                                },
                                                cx,
                                            )
                                        }))
                                        .when(single, |row| row.child(div().flex_1().min_w_0()))
                                }))
                            }),
                    )
                    .when(!recent_rows.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(7.))
                                .pt(px(2.))
                                .children(recent_rows.into_iter().map(|(i, name, folder)| {
                                    div()
                                        .id(SharedString::from(format!("recent-{i}")))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_folder(
                                                folder.clone(),
                                                SourceKind::LocalFolder,
                                                cx,
                                            );
                                        }))
                                        .cursor_pointer()
                                        .h(px(36.))
                                        .px(px(13.))
                                        .rounded_full()
                                        .bg(t.surface_container())
                                        .hover(|s| s.bg(t.surface_high()))
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(icon(
                                            "icons/folder.svg",
                                            px(14.),
                                            t.on_surface_variant(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.on_surface_variant())
                                                .child(name),
                                        )
                                })),
                        )
                    }),
            )
    }

    // === AUTHENTIC MATERIAL 3 EXPRESSIVE SETTINGS DIALOG (ZERO RAINBOW SLOP, ZERO NESTED CARDS) ===
    fn render_settings_modal(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("settings-backdrop")
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.settings_open = false;
                    cx.notify();
                }),
            )
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .absolute()
            .inset_0()
            .bg(theme::hex_alpha(0x08080A, 0xB8))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("settings-dialog")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .w(px(660.))
                    .p(px(28.))
                    .rounded(px(28.))
                    .bg(t.surface_low())
                    .shadow(theme::dialog_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    // Header
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(24.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child("Settings"),
                            )
                            .child(
                                div()
                                    .id("close-settings-btn")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_open = false;
                                        cx.notify();
                                    }))
                                    .cursor_pointer()
                                    .w(px(40.))
                                    .h(px(40.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_high()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/x.svg", px(18.), t.on_surface_variant())),
                            ),
                    )
                    // 1. Hardware Performance Tier (Potato → Monster, M3E Connected Button Group)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(9.))
                                            .child(icon(
                                                "icons/gpu.svg",
                                                px(18.),
                                                t.on_surface_variant(),
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(16.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.on_surface())
                                                    .child("Performance Tier"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.on_surface_variant())
                                            .child(format!(
                                                "{} ({:.0} GB)",
                                                self.gpu.name, self.gpu.vram_gb
                                            )),
                                    ),
                            )
                            .child(
                                div().flex().gap(px(3.)).children(
                                    VramProfile::ALL.into_iter().enumerate().map(|(i, p)| {
                                        let on = self.config.vram_profile == p;
                                        let mut b = div()
                                            .id(SharedString::from(format!("vram-{p:?}")))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_vram_profile(p, cx);
                                            }))
                                            .cursor_pointer()
                                            .flex_1()
                                            .h(px(50.))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(1.));
                                        b = if on {
                                            b.rounded_full()
                                                .bg(t.primary())
                                                .text_color(t.on_primary())
                                        } else {
                                            let e = b
                                                .bg(t.surface_high())
                                                .hover(|s| s.bg(t.surface_highest()))
                                                .text_color(t.on_surface_variant());
                                            if i == 0 {
                                                e.rounded_l(px(25.)).rounded_r(px(8.))
                                            } else if i == VramProfile::ALL.len() - 1 {
                                                e.rounded_l(px(8.)).rounded_r(px(25.))
                                            } else {
                                                e.rounded(px(8.))
                                            }
                                        };
                                        b.child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(p.label()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(if on {
                                                    t.on_primary()
                                                } else {
                                                    t.on_surface_variant()
                                                })
                                                .child(p.vram_badge()),
                                        )
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(t.on_surface_variant())
                                    .child(self.config.vram_profile.description()),
                            ),
                    )
                    // 1b. Backend, Model & Warm Engine
                    .child(
                        div()
                            .flex()
                            .gap(px(16.))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.on_surface_variant())
                                            .child("Compute Backend"),
                                    )
                                    .child(
                                        div().flex().gap(px(3.)).children(
                                            ComputeBackend::ALL.into_iter().enumerate().map(
                                                |(i, be)| {
                                                    let on = self.config.compute_backend == be;
                                                    let mut b = div()
                                                        .id(SharedString::from(format!("be-{be:?}")))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.set_compute_backend(be, cx);
                                                            },
                                                        ))
                                                        .cursor_pointer()
                                                        .flex_1()
                                                        .h(px(38.))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .text_size(px(13.))
                                                        .font_weight(FontWeight::SEMIBOLD);
                                                    b = if on {
                                                        b.rounded_full()
                                                            .bg(t.primary())
                                                            .text_color(t.on_primary())
                                                    } else {
                                                        let e = b
                                                            .bg(t.surface_high())
                                                            .hover(|s| s.bg(t.surface_highest()))
                                                            .text_color(t.on_surface_variant());
                                                        if i == 0 {
                                                            e.rounded_l(px(19.)).rounded_r(px(6.))
                                                        } else if i == ComputeBackend::ALL.len() - 1
                                                        {
                                                            e.rounded_l(px(6.)).rounded_r(px(19.))
                                                        } else {
                                                            e.rounded(px(6.))
                                                        }
                                                    };
                                                    b.child(be.label())
                                                },
                                            ),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.on_surface_variant())
                                            .child("AI Model"),
                                    )
                                    .child(
                                        div().flex().gap(px(3.)).children(
                                            AiModelChoice::ALL.into_iter().enumerate().map(
                                                |(i, m)| {
                                                    let on = self.config.ai_model == m;
                                                    let installed = self.config.ai.has_model(m);
                                                    let mut b = div()
                                                        .id(SharedString::from(format!("mod-{m:?}")))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.set_ai_model(m, cx);
                                                            },
                                                        ))
                                                        .cursor_pointer()
                                                        .flex_1()
                                                        .h(px(38.))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .text_size(px(13.))
                                                        .font_weight(FontWeight::SEMIBOLD);
                                                    b = if on {
                                                        b.rounded_full()
                                                            .bg(t.primary())
                                                            .text_color(t.on_primary())
                                                    } else {
                                                        let e = b
                                                            .bg(t.surface_high())
                                                            .hover(|s| s.bg(t.surface_highest()))
                                                            .text_color(if installed {
                                                                t.on_surface_variant()
                                                            } else {
                                                                theme::hex_alpha(t.scheme.on_surface_variant, 0x66)
                                                            });
                                                        if i == 0 {
                                                            e.rounded_l(px(19.)).rounded_r(px(6.))
                                                        } else if i == AiModelChoice::ALL.len() - 1
                                                        {
                                                            e.rounded_l(px(6.)).rounded_r(px(19.))
                                                        } else {
                                                            e.rounded(px(6.))
                                                        }
                                                    };
                                                    b.child(m.label())
                                                },
                                            ),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("warm-ai-toggle")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_warm_ai_server(cx);
                            }))
                            .cursor_pointer()
                            .px(px(14.))
                            .py(px(10.))
                            .rounded(px(16.))
                            .bg(t.surface_container())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.on_surface())
                                            .child("Keep AI engine warm"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(t.on_surface_variant())
                                            .child("Caches prompt embeddings and model weights between edits"),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(46.))
                                    .h(px(26.))
                                    .rounded_full()
                                    .bg(if self.config.warm_ai_server {
                                        t.primary()
                                    } else {
                                        t.surface_highest()
                                    })
                                    .px(px(3.))
                                    .flex()
                                    .items_center()
                                    .when(self.config.warm_ai_server, |el| el.justify_end())
                                    .child(
                                        div()
                                            .w(px(20.))
                                            .h(px(20.))
                                            .rounded_full()
                                            .bg(if self.config.warm_ai_server {
                                                t.on_primary()
                                            } else {
                                                t.on_surface_variant()
                                            }),
                                    ),
                            ),
                    )
                    .child(div().w_full().h(px(1.)).bg(t.surface_high()))
                    // 2. Theme (Material You circular palette bubbles!)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(9.))
                                    .child(icon(
                                        "icons/palette.svg",
                                        px(18.),
                                        t.on_surface_variant(),
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.on_surface())
                                            .child("Theme"),
                                    ),
                            )
                            .child(
                                div().flex().justify_between().gap(px(8.)).children(
                                    [
                                        ThemeMode::MonoChalk,
                                        ThemeMode::RoseSilk,
                                        ThemeMode::NordicSage,
                                        ThemeMode::StudioLight,
                                        ThemeMode::DynamicDark,
                                    ]
                                    .into_iter()
                                    .map(|m| {
                                        let on = self.config.theme_mode == m;
                                        let (bg_sw, fg_sw) = theme_swatch_colors(m);
                                        div()
                                            .id(SharedString::from(format!("theme-{m:?}")))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_theme_mode(m, cx);
                                            }))
                                            .cursor_pointer()
                                            .flex_1()
                                            .py(px(8.))
                                            .rounded(px(16.))
                                            .hover(|s| s.bg(t.surface_container()))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .w(px(46.))
                                                    .h(px(46.))
                                                    .rounded_full()
                                                    .bg(theme::hex(bg_sw))
                                                    .border_2()
                                                    .border_color(if on {
                                                        t.primary()
                                                    } else {
                                                        t.surface_highest()
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        div()
                                                            .w(px(24.))
                                                            .h(px(24.))
                                                            .rounded_full()
                                                            .bg(theme::hex(fg_sw))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .when(on, |c| {
                                                                c.child(icon(
                                                                    "icons/check.svg",
                                                                    px(14.),
                                                                    theme::hex(bg_sw),
                                                                ))
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(if on {
                                                        FontWeight::BOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .text_color(if on {
                                                        t.on_surface()
                                                    } else {
                                                        t.on_surface_variant()
                                                    })
                                                    .child(m.label()),
                                            )
                                    }),
                                ),
                            ),
                    )
                    .child(div().w_full().h(px(1.)).bg(t.surface_high()))
                    // 3 & 4: Hotkeys & Window Controls (clean M3E Connected Button Groups)
                    .child(
                        div()
                            .flex()
                            .gap(px(20.))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(icon(
                                                "icons/keyboard.svg",
                                                px(17.),
                                                t.on_surface_variant(),
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(16.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.on_surface())
                                                    .child("Hotkeys"),
                                            ),
                                    )
                                    .child(
                                        div().flex().gap(px(3.)).children(
                                            [
                                                (HotkeyPreset::Asdf, "A S D F"),
                                                (HotkeyPreset::Arrows, "← ↓ ↑ →"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, (preset, label))| {
                                                let on = self.config.hotkeys.preset == preset;
                                                let mut b = div()
                                                    .id(SharedString::from(format!("hk-{preset:?}")))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.set_hotkey_preset(preset, cx);
                                                    }))
                                                    .cursor_pointer()
                                                    .flex_1()
                                                    .h(px(44.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(15.))
                                                    .font_weight(FontWeight::SEMIBOLD);
                                                b = if on {
                                                    b.rounded_full()
                                                        .bg(t.primary())
                                                        .text_color(t.on_primary())
                                                } else {
                                                    let e = b
                                                        .bg(t.surface_high())
                                                        .hover(|s| s.bg(t.surface_highest()))
                                                        .text_color(t.on_surface_variant());
                                                    if i == 0 {
                                                        e.rounded_l(px(22.)).rounded_r(px(8.))
                                                    } else {
                                                        e.rounded_l(px(8.)).rounded_r(px(22.))
                                                    }
                                                };
                                                b.child(label)
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(icon(
                                                "icons/window.svg",
                                                px(17.),
                                                t.on_surface_variant(),
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(16.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.on_surface())
                                                    .child("Window Buttons"),
                                            ),
                                    )
                                    .child(
                                        div().flex().gap(px(3.)).children(
                                            [
                                                WindowControlsMode::Auto,
                                                WindowControlsMode::Show,
                                                WindowControlsMode::Hide,
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, wc)| {
                                                let on = self.config.window_controls == wc;
                                                let mut b = div()
                                                    .id(SharedString::from(format!(
                                                        "wc-mode-{wc:?}"
                                                    )))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.set_window_controls(wc, cx);
                                                    }))
                                                    .cursor_pointer()
                                                    .flex_1()
                                                    .h(px(44.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(15.))
                                                    .font_weight(FontWeight::SEMIBOLD);
                                                b = if on {
                                                    b.rounded_full()
                                                        .bg(t.primary())
                                                        .text_color(t.on_primary())
                                                } else {
                                                    let e = b
                                                        .bg(t.surface_high())
                                                        .hover(|s| s.bg(t.surface_highest()))
                                                        .text_color(t.on_surface_variant());
                                                    if i == 0 {
                                                        e.rounded_l(px(22.)).rounded_r(px(8.))
                                                    } else if i == 2 {
                                                        e.rounded_l(px(8.)).rounded_r(px(22.))
                                                    } else {
                                                        e.rounded(px(8.))
                                                    }
                                                };
                                                b.child(wc.label())
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    // Footer
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt(px(2.))
                            .text_size(px(14.))
                            .text_color(t.on_surface_variant())
                            .child({
                                let be = self.config.ai.resolve_backend(self.config.compute_backend);
                                match (
                                    self.config.ai.has_flux2_edit(),
                                    self.config.ai.has_flux_erase(),
                                ) {
                                    (true, true) => format!(
                                        "{} ready, {} + FLUX.1-Fill",
                                        be.label(),
                                        self.config.ai_model.label()
                                    ),
                                    (true, false) => format!(
                                        "{} ready, {}",
                                        be.label(),
                                        self.config.ai_model.label()
                                    ),
                                    (false, true) => format!("{} ready, FLUX.1-Fill", be.label()),
                                    (false, false) => "Local CPU fallback active".to_string(),
                                }
                            })
                            .child(format!("Atelje {}", env!("CARGO_PKG_VERSION"))),
                    ),
            )
    }
}
