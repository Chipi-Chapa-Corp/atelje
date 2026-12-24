use atelje_core::{
    DocScanMode, HotkeyPreset, PhotoDecision, SourceKind, ThemeMode, VramProfile,
    WindowControlsMode,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, ScrollDelta, ScrollEvent, SharedString, Window, WindowControlArea,
    div, img, px, relative,
};

use crate::app::{AteljeApp, DarkroomTab, FaderKind, GalleryFilter, MaskBrushMode, ViewMode};
use crate::icons::icon;
use crate::theme::{self, Theme};

fn fader_accent_rgb(kind: FaderKind) -> u32 {
    match kind {
        FaderKind::Shadows => 0x7C9CE5,
        FaderKind::Highlights => 0xE8B86D,
        FaderKind::Dehaze => 0x62C4D0,
        FaderKind::Denoise => 0xB29BE8,
        FaderKind::Detail => 0x72CE9C,
        FaderKind::Vibrance => 0xE68592,
        FaderKind::ColorRadius | FaderKind::ColorTolerance => 0x6EC5D8,
        FaderKind::DoubleOpacity => 0xE0A27A,
        FaderKind::Rotation => 0xD8B888,
    }
}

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
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_key_up(cx.listener(Self::handle_key_up))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.dragging_cull_pan
                        || this.dragging_fader.is_some()
                        || this.dragging_split
                        || this.dragging_pan
                    {
                        this.dragging_cull_pan = false;
                        this.dragging_fader = None;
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
                                .px(px(20.))
                                .py(px(11.))
                                .rounded_full()
                                .bg(t.surface_highest())
                                .text_color(t.on_surface())
                                .text_size(px(14.))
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
            .h(px(60.))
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
                    && self
                        .current_folder
                        .as_ref()
                        .and_then(|p| p.parent())
                        .is_some_and(|p| p.is_dir());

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
                                .w(px(40.))
                                .h(px(40.))
                                .rounded_full()
                                .bg(t.surface_low())
                                .hover(|s| s.bg(t.surface_high()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("icons/arrow-up.svg", px(17.), t.on_surface())),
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
                            .h(px(42.))
                            .px(px(16.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .hover(|s| s.bg(t.surface_highest()))
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(icon(src_icon, px(18.), t.on_surface()))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child(self.album_name.clone()),
                            )
                            .child(icon(
                                "icons/chevron-down.svg",
                                px(15.),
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
                            .h(px(40.))
                            .px(px(14.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(icon("icons/layers.svg", px(16.), t.on_surface_variant()))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child(format!("Burst {burst_pos} / {burst_count}")),
                            ),
                    )
                    .when(stack_len >= 3, |el| {
                        let two_on = self.cull_pane_count == 2;
                        let three_on = self.cull_pane_count >= 3;
                        el.child(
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
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_l(px(20.))
                                        .rounded_r(px(8.))
                                        .bg(if two_on {
                                            t.primary_container()
                                        } else {
                                            t.surface_low()
                                        })
                                        .hover(|s| {
                                            if two_on {
                                                s
                                            } else {
                                                s.bg(t.surface_high())
                                            }
                                        })
                                        .text_color(if two_on {
                                            t.on_primary_container()
                                        } else {
                                            t.on_surface_variant()
                                        })
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::BOLD)
                                        .flex()
                                        .items_center()
                                        .child("2-up"),
                                )
                                .child(
                                    div()
                                        .id("cull-3up-btn")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.set_cull_pane_count(3, cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_l(px(8.))
                                        .rounded_r(px(20.))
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
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::BOLD)
                                        .flex()
                                        .items_center()
                                        .child("3-up"),
                                ),
                        )
                    })
                    .into_any_element()
            }
            ViewMode::Darkroom => {
                let can_undo = !self.undo_stack.is_empty();
                let can_redo = !self.redo_stack.is_empty();
                let unsaved = self
                    .darkroom_photo_idx
                    .is_some_and(|idx| self.has_unsaved_changes(idx));

                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.back_pill(t, "Gallery".into(), ViewMode::Gallery, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .child(
                                div()
                                    .id("darkroom-undo-btn")
                                    .on_click(cx.listener(|this, _, _, cx| this.undo(cx)))
                                    .cursor_pointer()
                                    .h(px(40.))
                                    .px(px(13.))
                                    .rounded_l(px(20.))
                                    .rounded_r(px(8.))
                                    .bg(t.surface_low())
                                    .hover(|s| s.bg(t.surface_high()))
                                    .opacity(if can_undo { 1.0 } else { 0.4 })
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icon("icons/undo.svg", px(16.), t.on_surface()))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.on_surface())
                                            .child("Undo"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("darkroom-redo-btn")
                                    .on_click(cx.listener(|this, _, _, cx| this.redo(cx)))
                                    .cursor_pointer()
                                    .h(px(40.))
                                    .w(px(40.))
                                    .rounded_l(px(8.))
                                    .rounded_r(px(20.))
                                    .bg(t.surface_low())
                                    .hover(|s| s.bg(t.surface_high()))
                                    .opacity(if can_redo { 1.0 } else { 0.4 })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/redo.svg", px(16.), t.on_surface())),
                            ),
                    )
                    .when(unsaved, |el| {
                        el.child(
                            div()
                                .h(px(34.))
                                .px(px(12.))
                                .rounded_full()
                                .bg(theme::hex_alpha(0xE8B86D, 0x26))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .w(px(7.))
                                        .h(px(7.))
                                        .rounded_full()
                                        .bg(theme::hex(0xE8B86D)),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme::hex(0xF0CA8C))
                                        .child("Unsaved"),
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
            .gap(px(4.))
            .children(tabs.into_iter().enumerate().map(|(i, (tab, svg_path, id))| {
                let active = self.darkroom_tab == tab;
                let mut btn = div()
                    .id(id)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.darkroom_tab = tab;
                        this.color_pick_cursor = None;
                        cx.notify();
                    }))
                    .cursor_pointer()
                    .w(px(54.))
                    .h(px(42.))
                    .flex()
                    .items_center()
                    .justify_center();

                btn = if active {
                    btn.rounded_full().bg(t.primary())
                } else {
                    let b = btn.bg(t.surface_low()).hover(|s| s.bg(t.surface_high()));
                    if i == 0 {
                        b.rounded_l(px(21.)).rounded_r(px(10.))
                    } else if i == 3 {
                        b.rounded_l(px(10.)).rounded_r(px(21.))
                    } else {
                        b.rounded(px(10.))
                    }
                };

                btn.child(icon(
                    svg_path,
                    px(19.),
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
                        .h(px(40.))
                        .px(px(16.))
                        .rounded_full()
                        .bg(t.error_container())
                        .hover(|s| s.opacity(0.92))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(icon("icons/trash.svg", px(16.), t.on_error_container()))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.on_error_container())
                                .child(format!("Trim {dropped_n}")),
                        ),
                )
            })
            .when(self.view == ViewMode::Cull, |el| {
                el.child(
                    div()
                        .id("cull-keep-best-only")
                        .on_click(cx.listener(|this, _, _, cx| this.keep_best_drop_rest(cx)))
                        .cursor_pointer()
                        .h(px(40.))
                        .px(px(16.))
                        .rounded_full()
                        .bg(t.tertiary_container())
                        .hover(|s| s.opacity(0.92))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(icon("icons/check.svg", px(16.), t.on_tertiary_container()))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.on_tertiary_container())
                                .child("Keep ★ #1 only"),
                        ),
                )
                .child(
                    div()
                        .id("cull-next-burst")
                        .on_click(cx.listener(|this, _, _, cx| this.step_cull_stack(1, cx)))
                        .cursor_pointer()
                        .h(px(40.))
                        .px(px(16.))
                        .rounded_full()
                        .bg(t.primary())
                        .hover(|s| s.opacity(0.92))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_color(t.on_primary())
                                .child("Next"),
                        )
                        .child(icon("icons/arrow-right.svg", px(15.), t.on_primary())),
                )
            })
            .when(self.view == ViewMode::Darkroom, |el| {
                el.child(
                    div()
                        .id("split-toggle-btn")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.split_compare = !this.split_compare;
                            cx.notify();
                        }))
                        .cursor_pointer()
                        .w(px(40.))
                        .h(px(40.))
                        .rounded_full()
                        .bg(if self.split_compare {
                            t.primary_container()
                        } else {
                            t.surface_low()
                        })
                        .hover(|s| s.bg(t.surface_high()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(
                            "icons/split.svg",
                            px(17.),
                            if self.split_compare {
                                t.on_primary_container()
                            } else {
                                t.on_surface_variant()
                            },
                        )),
                )
                .child(
                    // M3E Split Save Button: [ Save | ▾ ]
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            div()
                                .id("save-photo-btn")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_darkroom_photo(false, cx);
                                }))
                                .cursor_pointer()
                                .h(px(40.))
                                .px(px(16.))
                                .rounded_l_full()
                                .rounded_r(px(6.))
                                .bg(t.primary())
                                .hover(|s| s.opacity(0.92))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(icon("icons/save.svg", px(16.), t.on_primary()))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::EXTRA_BOLD)
                                        .text_color(t.on_primary())
                                        .child(if self.save_busy { "Saving…" } else { "Save" }),
                                ),
                        )
                        .child(
                            div()
                                .id("save-menu-btn")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_menu_open = !this.save_menu_open;
                                    this.settings_open = false;
                                    this.source_menu_open = false;
                                    cx.notify();
                                }))
                                .cursor_pointer()
                                .h(px(40.))
                                .w(px(34.))
                                .rounded_l(px(6.))
                                .rounded_r_full()
                                .bg(t.primary())
                                .hover(|s| s.opacity(0.92))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("icons/chevron-down.svg", px(14.), t.on_primary())),
                        ),
                )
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
                    .w(px(40.))
                    .h(px(40.))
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
                        px(18.),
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
                this.view = target;
                this.split_compare = false;
                this.save_menu_open = false;
                cx.notify();
            }))
            .cursor_pointer()
            .h(px(40.))
            .px(px(16.))
            .rounded_full()
            .bg(t.surface_high())
            .hover(|s| s.bg(t.surface_highest()))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon("icons/arrow-left.svg", px(16.), t.on_surface()))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::BOLD)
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
            .h(px(40.))
            .px(px(16.))
            .flex()
            .items_center()
            .text_size(px(14.))
            .font_weight(FontWeight::BOLD);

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
                e.rounded_l(px(20.)).rounded_r(px(9.))
            } else if is_last {
                e.rounded_l(px(9.)).rounded_r(px(20.))
            } else {
                e.rounded(px(9.))
            }
        };

        el.child(label)
    }

    // === M3E FILLED TONAL FOLDER / ALBUM CARD (SOLID FOOTER, ZERO OVERLAY SLOP) ===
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
        let mut top = div()
            .w_full()
            .h(px(110.))
            .bg(t.surface_high())
            .overflow_hidden();

        if let Some(im) = cover {
            top = top.child(
                img(im)
                    .size_full()
                    .rounded_t(px(20.))
                    .object_fit(ObjectFit::Cover),
            );
        } else {
            top = top.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(icon_path, px(30.), t.on_surface_variant())),
            );
        }

        div()
            .id(id)
            .on_click(cx.listener(on_click))
            .cursor_pointer()
            .flex_1()
            .min_w_0()
            .rounded(px(20.))
            .overflow_hidden()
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
            .flex_col()
            .child(top)
            .child(
                div()
                    .h(px(46.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(
                                icon_path,
                                px(16.),
                                if active {
                                    t.on_primary_container()
                                } else {
                                    t.on_surface_variant()
                                },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if active {
                                        t.on_primary_container()
                                    } else {
                                        t.on_surface()
                                    })
                                    .truncate()
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .h(px(24.))
                            .px(px(9.))
                            .rounded_full()
                            .bg(if active {
                                theme::hex_alpha(0x000000, 0x26)
                            } else {
                                t.surface_highest()
                            })
                            .text_color(if active {
                                t.on_primary_container()
                            } else {
                                t.on_surface_variant()
                            })
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .child(count),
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
        let sub_cols = ((usable_w / 228.0).floor() as usize).clamp(3, 6);
        let sub_row_count = subfolders.len().div_ceil(sub_cols);
        let subfolders_h = if sub_row_count > 0 {
            sub_row_count as f32 * (156.0 + 10.0) + 12.0
        } else {
            0.0
        };

        let scroll_viewport_h = (viewport_h - 60.0).max(200.0);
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

                                // Subtle M3E state-layer hover tint (no harsh border or radius snap!)
                                if is_hovered {
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .bg(theme::hex_alpha(0xFFFFFF, 0x10)),
                                    );
                                }

                                if has_issues {
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .top(px(9.))
                                            .left(px(9.))
                                            .w(px(30.))
                                            .h(px(30.))
                                            .rounded(px(11.))
                                            .bg(t.overlay_dark())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/sparkles.svg",
                                                px(15.),
                                                theme::hex(0xE8B86D),
                                            )),
                                    );
                                }

                                if stack_len > 1 {
                                    let skimmed = skim_pos > 0;
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .top(px(9.))
                                            .right(px(9.))
                                            .h(px(30.))
                                            .px(px(10.))
                                            .rounded(px(11.))
                                            .bg(if skimmed {
                                                t.primary()
                                            } else {
                                                t.overlay_dark()
                                            })
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(icon(
                                                "icons/layers.svg",
                                                px(14.),
                                                if skimmed {
                                                    t.on_primary()
                                                } else {
                                                    t.on_surface()
                                                },
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight::EXTRA_BOLD)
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
                                            .bottom(px(9.))
                                            .right(px(9.))
                                            .w(px(30.))
                                            .h(px(30.))
                                            .rounded(px(11.))
                                            .bg(t.tertiary())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/check.svg",
                                                px(16.),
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

    // === SCREEN 2: EQUAL-SIZE SYNCHRONIZED BURST COMPARE (2-UP / 3-UP) ===
    fn render_cull(
        &self,
        t: Theme,
        viewport_w: f32,
        viewport_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(stack) = self.stacks.get(self.active_stack_idx) else {
            return div().size_full().into_any_element();
        };
        let slots = if self.cull_slots.is_empty() {
            stack.photo_indices.iter().take(2).copied().collect::<Vec<_>>()
        } else {
            self.cull_slots.clone()
        };
        let pane_count = slots.len().max(1);
        let strip_h = 74.0f32;
        let pane_gap = 10.0f32;
        let stage_w = (viewport_w - 28.0 - pane_gap * (pane_count.saturating_sub(1) as f32))
            / pane_count as f32;
        let stage_h = (viewport_h - 60.0 - strip_h - 24.0).max(260.0);
        let zoom = self.cull_zoom.clamp(1.0, 6.0);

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

                        div()
                            .id(SharedString::from(format!("cull-pane-{slot_idx}")))
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .rounded(px(20.))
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
                            // Aspect-fitted photo canvas synchronized across all panes
                            .child(
                                div()
                                    .absolute()
                                    .left(px(img_left))
                                    .top(px(img_top))
                                    .w(px(disp_w))
                                    .h(px(disp_h))
                                    .when(is_dropped, |el| el.opacity(0.32))
                                    .when_some(img_arc, |el, im| {
                                        el.child(img(im).size_full().object_fit(ObjectFit::Fill))
                                    }),
                            )
                            // Subtle centered M3E focus pill indicator (never clips rounded corners or shifts size)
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
                            // Top-left rank & decision badge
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
                                                "{}#{frame_rank}",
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
                                            .w(px(34.))
                                            .h(px(34.))
                                            .rounded_full()
                                            .bg(t.surface_high())
                                            .hover(|s| s.bg(t.surface_highest()))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon("icons/edit.svg", px(14.), t.on_surface())),
                                    ),
                            )
                    }))
                    // Shared synchronized zoom control pill
                    .child(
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
                            ),
                    ),
            )
            // Fixed-size 56×56 M3E filmstrip (ZERO horizontal jitter!)
            .child(
                div()
                    .h(px(strip_h))
                    .w_full()
                    .px(px(10.))
                    .rounded(px(20.))
                    .bg(t.surface_low())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(14.))
                    .child(
                        div()
                            .id("cull-strip")
                            .flex_1()
                            .min_w_0()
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
                                    .w(px(56.))
                                    .h(px(56.))
                                    .rounded(px(14.))
                                    .overflow_hidden()
                                    .bg(t.surface_container())
                                    .when(p.decision == PhotoDecision::Dropped, |el| {
                                        el.opacity(0.32)
                                    });

                                if let Some(im) = thumb {
                                    th = th.child(
                                        img(im)
                                            .size_full()
                                            .rounded(px(14.))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                }
                                if let Some(s) = shown_slot {
                                    th = th.child(
                                        div()
                                            .absolute()
                                            .top(px(4.))
                                            .left(px(4.))
                                            .w(px(20.))
                                            .h(px(20.))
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
                                            .text_size(px(11.))
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(format!("{}", s + 1)),
                                    );
                                } else {
                                    th = th.child(
                                        div()
                                            .absolute()
                                            .top(px(4.))
                                            .left(px(4.))
                                            .px(px(5.))
                                            .h(px(18.))
                                            .rounded(px(6.))
                                            .bg(t.overlay_dark())
                                            .text_color(t.on_surface_variant())
                                            .text_size(px(10.))
                                            .font_weight(FontWeight::BOLD)
                                            .flex()
                                            .items_center()
                                            .child(format!("#{}", pos + 1)),
                                    );
                                }
                                if p.decision != PhotoDecision::Undecided {
                                    th = th.child(
                                        div()
                                            .absolute()
                                            .bottom_0()
                                            .left_0()
                                            .right_0()
                                            .h(px(5.))
                                            .bg(if p.decision == PhotoDecision::Kept {
                                                t.tertiary()
                                            } else {
                                                t.error()
                                            }),
                                    );
                                }
                                th
                            })),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.on_surface_variant())
                            .child(format!("{} frames", stack.len())),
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
            return self.render_split_compare(t, cx).into_any_element();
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
        let photo_aspect = (src_w / src_h).clamp(0.25, 4.0);

        let sidebar_w = 284.0f32;
        let header_h = 60.0f32;
        let left_offset = if self.panel_hidden {
            14.0
        } else {
            14.0 + sidebar_w + 12.0
        };
        let stage_w = (viewport_w - left_offset - 14.0).max(320.0);
        let stage_h = (viewport_h - header_h - 14.0).max(260.0);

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
        let max_pan_x = ((disp_w - stage_w) * 0.5).max(0.0);
        let max_pan_y = ((disp_h - stage_h) * 0.5).max(0.0);
        let pan_x = self.darkroom_pan.0.clamp(-max_pan_x, max_pan_x);
        let pan_y = self.darkroom_pan.1.clamp(-max_pan_y, max_pan_y);
        let img_left_local = (stage_w - disp_w) * 0.5 + pan_x;
        let img_top_local = (stage_h - disp_h) * 0.5 + pan_y;
        let img_origin_x = left_offset + img_left_local;
        let img_origin_y = header_h + img_top_local;

        let thumb_fallback = self.darkroom_thumb_fallback.clone();
        let stage_img = self
            .darkroom_edited
            .clone()
            .or_else(|| self.darkroom_original.clone());
        let hires_loaded = self.darkroom_hires_loaded;
        let fade_alpha = self.darkroom_fade_alpha;
        let is_color_pick = self.darkroom_tab == DarkroomTab::ColorPick;
        let is_mask_click =
            self.darkroom_tab == DarkroomTab::Tone && (self.mask_tool_active || has_mask);
        let picker_ring_px = (sample_radius as f32 * 2.0 * (disp_w / src_w)).clamp(10.0, 140.0);

        div()
            .size_full()
            .px(px(14.))
            .pb(px(14.))
            .flex()
            .gap(px(12.))
            .when(!self.panel_hidden, |el| {
                el.child(
                    div()
                        .w(px(sidebar_w))
                        .h_full()
                        .flex()
                        .flex_col()
                        .gap(px(9.))
                        .when(has_mask, |col| {
                            col.child(
                                div()
                                    .h(px(44.))
                                    .px(px(12.))
                                    .rounded_full()
                                    .bg(t.primary_container())
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(9.))
                                            .when_some(self.mask_silhouette.clone(), |el, sil| {
                                                el.child(
                                                    div()
                                                        .w(px(24.))
                                                        .h(px(24.))
                                                        .rounded(px(7.))
                                                        .overflow_hidden()
                                                        .child(img(sil).size_full()),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(t.on_primary_container())
                                                    .child(if mask_inverted {
                                                        "Mask (Inverted)"
                                                    } else {
                                                        "Mask 1"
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
                                            .w(px(28.))
                                            .h(px(28.))
                                            .rounded_full()
                                            .bg(theme::hex_alpha(0x000000, 0x38))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/x.svg",
                                                px(13.),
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
                div()
                    .id("darkroom-photo-stage")
                    .relative()
                    .flex_1()
                    .h_full()
                    .rounded(px(20.))
                    .overflow_hidden()
                    .bg(t.surface_container())
                    .when(is_color_pick || is_mask_click, |el| el.cursor_crosshair())
                    .when(zoom > 1.01 && !is_color_pick && !is_mask_click, |el| {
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
                            if is_color_pick || is_mask_click {
                                let u =
                                    (f32::from(ev.position.x) - img_origin_x) / disp_w.max(1.0);
                                let v =
                                    (f32::from(ev.position.y) - img_origin_y) / disp_h.max(1.0);
                                this.handle_stage_click(u, v, cx);
                            } else if this.darkroom_zoom > 1.01 {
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
                            .rounded(px(if zoom > 1.01 { 0. } else { 14. }))
                            .overflow_hidden()
                            .when(!hires_loaded || fade_alpha < 0.99, |el| {
                                el.when_some(thumb_fallback, |el2, im| {
                                    el2.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .child(img(im).size_full().object_fit(ObjectFit::Fill)),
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
                                            .child(img(im).size_full().object_fit(ObjectFit::Fill)),
                                    )
                                })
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
                            }),
                    )
                    // Subtle loading badge while full-res decodes/downloads
                    .when(!hires_loaded, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(14.))
                                .right(px(14.))
                                .h(px(32.))
                                .px(px(13.))
                                .rounded_full()
                                .bg(t.overlay_dark())
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .w(px(7.))
                                        .h(px(7.))
                                        .rounded_full()
                                        .bg(theme::hex(0x62C4D0)),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(t.on_surface())
                                        .child("Loading full res…"),
                                ),
                        )
                    })
                    // Floating bottom-right Rotate + Zoom pill
                    .child(
                        div()
                            .absolute()
                            .right(px(14.))
                            .bottom(px(14.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .h(px(42.))
                            .p(px(4.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .shadow(theme::floating_shadow())
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id("stage-rot-ccw")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rotate_darkroom_90(-1, cx);
                                    }))
                                    .cursor_pointer()
                                    .w(px(34.))
                                    .h(px(34.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/rotate-ccw.svg", px(16.), t.on_surface())),
                            )
                            .child(
                                div()
                                    .id("stage-rot-cw")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rotate_darkroom_90(1, cx);
                                    }))
                                    .cursor_pointer()
                                    .w(px(34.))
                                    .h(px(34.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/rotate-cw.svg", px(16.), t.on_surface())),
                            )
                            .child(div().w(px(1.)).h(px(20.)).mx(px(3.)).bg(t.surface_highest()))
                            .child(
                                div()
                                    .id("stage-zoom-out")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_darkroom_zoom(0.8, cx);
                                    }))
                                    .cursor_pointer()
                                    .w(px(34.))
                                    .h(px(34.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/zoom-out.svg", px(16.), t.on_surface())),
                            )
                            .child(
                                div()
                                    .id("stage-zoom-reset")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_darkroom_view(cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(34.))
                                    .px(px(11.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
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
                                    .w(px(34.))
                                    .h(px(34.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/zoom-in.svg", px(16.), t.on_surface())),
                            ),
                    )
                    .when(has_mask, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left(px(14.))
                                .bottom(px(14.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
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
                                                    if !this.erase_busy {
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
                                                        .child(if self.erase_busy {
                                                            "Erasing…"
                                                        } else {
                                                            "Erase"
                                                        }),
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
                                                .id("ctx-brush-toggle")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.mask_brush_mode = match this.mask_brush_mode
                                                    {
                                                        MaskBrushMode::ClickSegment => {
                                                            MaskBrushMode::PaintAdd
                                                        }
                                                        MaskBrushMode::PaintAdd => {
                                                            MaskBrushMode::PaintSubtract
                                                        }
                                                        MaskBrushMode::PaintSubtract => {
                                                            MaskBrushMode::ClickSegment
                                                        }
                                                    };
                                                    cx.notify();
                                                }))
                                                .cursor_pointer()
                                                .h(px(34.))
                                                .px(px(14.))
                                                .rounded_full()
                                                .bg(if self.mask_brush_mode
                                                    != MaskBrushMode::ClickSegment
                                                {
                                                    t.secondary_container()
                                                } else {
                                                    t.surface_high()
                                                })
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(icon(
                                                    "icons/brush.svg",
                                                    px(15.),
                                                    t.on_surface(),
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(px(14.))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(t.on_surface())
                                                        .child(match self.mask_brush_mode {
                                                            MaskBrushMode::ClickSegment => "Brush",
                                                            MaskBrushMode::PaintAdd => "Brush +",
                                                            MaskBrushMode::PaintSubtract => {
                                                                "Brush −"
                                                            }
                                                        }),
                                                ),
                                        )
                                        .child(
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
                                        ),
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
                                        .child(icon(
                                            "icons/detail.svg",
                                            px(16.),
                                            theme::hex(0x72CE9C),
                                        ))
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

    fn render_tone_panel(
        &self,
        t: Theme,
        photo_idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let photo = &self.photos[photo_idx];
        let tone = &photo.recipe.tone;
        let has_mask = photo.recipe.active_mask.is_some();
        let mask_on = self.mask_tool_active;
        let has_edits = !photo.recipe.is_identity() || has_mask;

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(!has_mask, |col| {
                col.child(
                    div()
                        .id("tone-mask-tool-btn")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mask_tool_active = !this.mask_tool_active;
                            cx.notify();
                        }))
                        .cursor_pointer()
                        .h(px(44.))
                        .px(px(14.))
                        .rounded(px(16.))
                        .bg(if mask_on {
                            t.primary()
                        } else {
                            t.surface_container()
                        })
                        .hover(|s| s.opacity(0.94))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(9.))
                                .child(icon(
                                    "icons/mask.svg",
                                    px(17.),
                                    if mask_on {
                                        t.on_primary()
                                    } else {
                                        theme::hex(0xB29BE8)
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(if mask_on {
                                            t.on_primary()
                                        } else {
                                            t.on_surface()
                                        })
                                        .child("Select Object"),
                                ),
                        )
                        .child(
                            div()
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(8.))
                                .bg(if mask_on {
                                    theme::hex_alpha(0x000000, 0x24)
                                } else {
                                    t.surface_high()
                                })
                                .text_size(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(if mask_on {
                                    t.on_primary()
                                } else {
                                    t.on_surface_variant()
                                })
                                .flex()
                                .items_center()
                                .child(if mask_on { "Click photo" } else { "M" }),
                        ),
                )
            })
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
            .when(has_edits, |col| {
                col.child(
                    div()
                        .id("tone-reset-all")
                        .on_click(cx.listener(|this, _, _, cx| this.reset_all_edits(cx)))
                        .cursor_pointer()
                        .h(px(38.))
                        .px(px(14.))
                        .rounded_full()
                        .bg(t.surface_low())
                        .hover(|s| s.bg(t.surface_high()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(7.))
                        .child(icon("icons/reset.svg", px(15.), t.on_surface_variant()))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.on_surface_variant())
                                .child("Reset all adjustments"),
                        ),
                )
            })
            .child(div().flex_1())
            .children(photo.issues.iter().enumerate().map(|(i, issue)| {
                let applied = self.is_issue_applied(photo_idx, i);
                let accent = match issue.kind {
                    atelje_core::IssueKind::Straighten { .. } => 0xD8B888,
                    atelje_core::IssueKind::LiftShadows { .. } => 0x7C9CE5,
                    atelje_core::IssueKind::RecoverHighlights { .. } => 0xE8B86D,
                    atelje_core::IssueKind::Dehaze { .. } => 0x62C4D0,
                    atelje_core::IssueKind::Denoise { .. } => 0xB29BE8,
                    atelje_core::IssueKind::SoftFocus => 0x72CE9C,
                    atelje_core::IssueKind::DocumentScan => 0x6EC5D8,
                };
                let ico = if applied {
                    "icons/check.svg"
                } else {
                    match issue.kind {
                        atelje_core::IssueKind::Straighten { .. } => "icons/straighten.svg",
                        atelje_core::IssueKind::DocumentScan => "icons/document.svg",
                        _ => "icons/sparkles.svg",
                    }
                };
                div()
                    .id(SharedString::from(format!("assist-{i}")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_issue_fix(i, cx);
                    }))
                    .cursor_pointer()
                    .h(px(44.))
                    .px(px(14.))
                    .rounded(px(16.))
                    .bg(if applied {
                        theme::hex_alpha(accent, 0x30)
                    } else {
                        t.surface_container()
                    })
                    .hover(|s| {
                        if applied {
                            s.bg(theme::hex_alpha(accent, 0x3D))
                        } else {
                            s.bg(t.surface_high())
                        }
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(icon(ico, px(16.), theme::hex(accent)))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child(issue.label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if applied {
                                theme::hex(accent)
                            } else {
                                t.on_surface_variant()
                            })
                            .child(if applied {
                                "Applied".into()
                            } else {
                                issue.detail.clone()
                            }),
                    )
            }))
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
            .gap(px(9.))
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
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(t.on_surface_variant())
                    .px(px(4.))
                    .child(if active {
                        "Picked colors stay vivid; rest is B&W."
                    } else {
                        "Click photo to sample average color in radius."
                    }),
            )
            .when(active, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(7.))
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
                                .h(px(36.))
                                .px(px(12.))
                                .rounded_full()
                                .bg(t.surface_container())
                                .hover(|s| s.bg(t.surface_high()))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .w(px(18.))
                                        .h(px(18.))
                                        .rounded_full()
                                        .bg(theme::hex(c.to_u32())),
                                )
                                .child(icon("icons/x.svg", px(13.), t.on_surface_variant()))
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
                        .h(px(40.))
                        .px(px(14.))
                        .rounded_full()
                        .bg(t.error_container())
                        .text_color(t.on_error_container())
                        .text_size(px(14.))
                        .font_weight(FontWeight::BOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child("Clear picked colors"),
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
            .gap(px(9.))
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
                    .px(px(14.))
                    .rounded(px(16.))
                    .bg(t.surface_container())
                    .hover(|s| s.bg(t.surface_high()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(icon("icons/blend.svg", px(17.), theme::hex(0xE0A27A)))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child("Blend"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::hex(0xE0A27A))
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
                        .h(px(40.))
                        .px(px(14.))
                        .rounded_full()
                        .bg(t.error_container())
                        .text_color(t.on_error_container())
                        .text_size(px(14.))
                        .font_weight(FontWeight::BOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child("Clear second exposure"),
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
                                let mut item = div()
                                    .id(SharedString::from(format!("de-pick-{idx}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.photos[photo_idx].recipe.double_exp.overlay_path =
                                            Some(p_path.clone());
                                        this.schedule_darkroom_render(cx);
                                    }))
                                    .cursor_pointer()
                                    .w(px(89.))
                                    .h(px(89.))
                                    .rounded(px(15.))
                                    .overflow_hidden()
                                    .bg(t.surface_high())
                                    .when(selected, |el| el.border_2().border_color(t.primary()));
                                if let Some(im) = thumb {
                                    item = item.child(
                                        img(im)
                                            .size_full()
                                            .rounded(px(15.))
                                            .object_fit(ObjectFit::Cover),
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

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("crop-rot-left")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rotate_darkroom_90(-1, cx);
                            }))
                            .cursor_pointer()
                            .flex_1()
                            .h(px(44.))
                            .rounded(px(16.))
                            .bg(t.surface_container())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(8.))
                            .child(icon("icons/rotate-ccw.svg", px(17.), t.on_surface()))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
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
                            .rounded(px(16.))
                            .bg(t.surface_container())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(8.))
                            .child(icon("icons/rotate-cw.svg", px(17.), t.on_surface()))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child("90° R"),
                            ),
                    ),
            )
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
                    .gap(px(4.))
                    .children(
                        [DocScanMode::Off, DocScanMode::Color, DocScanMode::BlackWhite]
                            .into_iter()
                            .enumerate()
                            .map(|(i, m)| {
                                let on = doc_mode == m;
                                let mut b = div()
                                    .id(SharedString::from(format!("doc-{m:?}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.photos[photo_idx].recipe.crop_doc.doc_scan = m;
                                        this.schedule_darkroom_render(cx);
                                    }))
                                    .cursor_pointer()
                                    .flex_1()
                                    .h(px(44.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD);
                                b = if on {
                                    b.rounded_full()
                                        .bg(t.primary())
                                        .text_color(t.on_primary())
                                } else {
                                    let e = b
                                        .bg(t.surface_low())
                                        .hover(|s| s.bg(t.surface_high()))
                                        .text_color(t.on_surface_variant());
                                    if i == 0 {
                                        e.rounded_l(px(20.)).rounded_r(px(9.))
                                    } else if i == 2 {
                                        e.rounded_l(px(9.)).rounded_r(px(20.))
                                    } else {
                                        e.rounded(px(9.))
                                    }
                                };
                                b.child(m.label())
                            }),
                    ),
            )
    }

    // === REIMAGINED SEMANTIC COLORED BIPOLAR M3E FADER WITH INLINE ↺ RESET ===
    #[allow(clippy::too_many_arguments)]
    fn render_fader(
        &self,
        t: Theme,
        kind: FaderKind,
        icon_path: &'static str,
        label: &'static str,
        value_text: String,
        norm: f32,
        active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pct = norm.clamp(0.0, 1.0);
        let fader_w = 284.0f32;
        let accent = fader_accent_rgb(kind);
        let bipolar = is_bipolar_fader(kind);
        let fill_color = if active {
            theme::hex_alpha(accent, 0x3D)
        } else {
            t.surface_high()
        };
        let thumb_bar_color = if active {
            theme::hex(accent)
        } else {
            theme::hex_alpha(accent, 0x70)
        };

        let (fill_left, fill_w) = if bipolar {
            if pct >= 0.5 {
                (0.5, pct - 0.5)
            } else {
                (pct, 0.5 - pct)
            }
        } else {
            (0.0, pct)
        };

        div()
            .id(SharedString::from(format!("fader-{kind:?}")))
            .relative()
            .h(px(48.))
            .w_full()
            .rounded(px(16.))
            .bg(t.surface_low())
            .overflow_hidden()
            .cursor_ew_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.reset_fader(kind, cx);
                        return;
                    }
                    this.dragging_fader = Some(kind);
                    let x = (f32::from(ev.position.x) - 14.0).clamp(0.0, fader_w);
                    this.set_fader_normalized(kind, x / fader_w, true, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if this.dragging_fader == Some(kind) {
                    let x = (f32::from(ev.position.x) - 14.0).clamp(0.0, fader_w);
                    this.set_fader_normalized(kind, x / fader_w, false, cx);
                }
            }))
            // Semantic pastel fill bar (center-outward for bipolar, left-to-right for unipolar)
            .when(fill_w > 0.004, |el| {
                el.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(fill_left))
                        .w(relative(fill_w))
                        .bg(fill_color),
                )
            })
            // Crisp vertical center-zero notch on bipolar faders
            .when(bipolar, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .bottom(px(10.))
                        .left(relative(0.5))
                        .w(px(1.5))
                        .rounded_full()
                        .bg(theme::hex_alpha(0xFFFFFF, 0x26)),
                )
            })
            // Sleek bottom semantic accent rail along the filled region (never overlaps label text!)
            .when(active && fill_w > 0.004, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(relative(fill_left))
                        .w(relative(fill_w))
                        .h(px(3.))
                        .bg(thumb_bar_color),
                )
            })
            // Foreground label, semantic icon badge, numeric value & inline ↺ reset button
            .child(
                div()
                    .relative()
                    .size_full()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(
                                div()
                                    .w(px(26.))
                                    .h(px(26.))
                                    .rounded(px(8.))
                                    .bg(theme::hex_alpha(accent, if active { 0x38 } else { 0x1E }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(icon_path, px(15.), theme::hex(accent))),
                            )
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if active {
                                        theme::hex(accent)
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
                                        .w(px(24.))
                                        .h(px(24.))
                                        .rounded_full()
                                        .bg(theme::hex_alpha(0x000000, 0x28))
                                        .hover(|s| s.bg(theme::hex_alpha(0x000000, 0x45)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(
                                            "icons/reset.svg",
                                            px(13.),
                                            t.on_surface(),
                                        )),
                                )
                            }),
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

    fn render_split_compare(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let before = self.darkroom_original.clone();
        let after = self.darkroom_edited.clone().or_else(|| before.clone());
        let pos = self.split_pos.clamp(0.05, 0.95);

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
                        el.child(img(im).size_full().object_fit(ObjectFit::Cover))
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
                                .child(img(im).size_full().object_fit(ObjectFit::Cover)),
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
                    .top(px(62.))
                    .left(px(16.))
                    .w(px(560.))
                    .p(px(18.))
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

    // === SETTINGS MODAL (INPUT-OCCLUDED, COLORED ICON SECTIONS, SWATCHES, KEYCAPS) ===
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
                    .w(px(640.))
                    .p(px(26.))
                    .rounded(px(28.))
                    .bg(t.surface_low())
                    .shadow(theme::dialog_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    // Modal title bar
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .w(px(38.))
                                            .h(px(38.))
                                            .rounded(px(12.))
                                            .bg(t.surface_high())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/settings.svg",
                                                px(20.),
                                                t.on_surface(),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(22.))
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .text_color(t.on_surface())
                                            .child("Settings"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("close-settings-btn")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_open = false;
                                        cx.notify();
                                    }))
                                    .cursor_pointer()
                                    .w(px(38.))
                                    .h(px(38.))
                                    .rounded_full()
                                    .bg(t.surface_high())
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/x.svg", px(16.), t.on_surface())),
                            ),
                    )
                    // Section 1: GPU Memory (Mint/Teal accent)
                    .child(
                        div()
                            .p(px(14.))
                            .rounded(px(20.))
                            .bg(t.surface_container())
                            .flex()
                            .flex_col()
                            .gap(px(11.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.))
                                            .child(
                                                div()
                                                    .w(px(30.))
                                                    .h(px(30.))
                                                    .rounded(px(9.))
                                                    .bg(theme::hex_alpha(0x72CE9C, 0x26))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(icon(
                                                        "icons/gpu.svg",
                                                        px(16.),
                                                        theme::hex(0x72CE9C),
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(t.on_surface())
                                                    .child("GPU Memory"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(px(28.))
                                            .px(px(11.))
                                            .rounded_full()
                                            .bg(theme::hex_alpha(0x72CE9C, 0x22))
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme::hex(0x72CE9C))
                                            .flex()
                                            .items_center()
                                            .child(format!(
                                                "{} ({:.0} GB)",
                                                self.gpu.name, self.gpu.vram_gb
                                            )),
                                    ),
                            )
                            .child(
                                div().flex().gap(px(8.)).children(
                                    [VramProfile::Lazy, VramProfile::Hybrid, VramProfile::Speed]
                                        .into_iter()
                                        .map(|p| {
                                            let on = self.config.vram_profile == p;
                                            div()
                                                .id(SharedString::from(format!("vram-{p:?}")))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_vram_profile(p, cx);
                                                }))
                                                .cursor_pointer()
                                                .flex_1()
                                                .h(px(42.))
                                                .rounded(px(if on { 21. } else { 13. }))
                                                .bg(if on {
                                                    theme::hex_alpha(0x72CE9C, 0x36)
                                                } else {
                                                    t.surface_high()
                                                })
                                                .hover(|s| {
                                                    if on {
                                                        s
                                                    } else {
                                                        s.bg(t.surface_highest())
                                                    }
                                                })
                                                .text_color(if on {
                                                    theme::hex(0x9EEBC0)
                                                } else {
                                                    t.on_surface_variant()
                                                })
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::BOLD)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(p.label())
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
                    // Section 2: Theme (Lavender accent + live dual color swatches)
                    .child(
                        div()
                            .p(px(14.))
                            .rounded(px(20.))
                            .bg(t.surface_container())
                            .flex()
                            .flex_col()
                            .gap(px(11.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .w(px(30.))
                                            .h(px(30.))
                                            .rounded(px(9.))
                                            .bg(theme::hex_alpha(0xB29BE8, 0x26))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/palette.svg",
                                                px(16.),
                                                theme::hex(0xB29BE8),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.on_surface())
                                            .child("Theme"),
                                    ),
                            )
                            .child(
                                div().flex().gap(px(7.)).children(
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
                                            .py(px(10.))
                                            .px(px(6.))
                                            .rounded(px(if on { 18. } else { 13. }))
                                            .bg(if on {
                                                t.primary_container()
                                            } else {
                                                t.surface_high()
                                            })
                                            .hover(|s| {
                                                if on {
                                                    s
                                                } else {
                                                    s.bg(t.surface_highest())
                                                }
                                            })
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .gap(px(7.))
                                            .child(
                                                div()
                                                    .w(px(28.))
                                                    .h(px(16.))
                                                    .rounded_full()
                                                    .bg(theme::hex(bg_sw))
                                                    .border_1()
                                                    .border_color(theme::hex_alpha(0xFFFFFF, 0x24))
                                                    .flex()
                                                    .items_center()
                                                    .justify_end()
                                                    .pr(px(3.))
                                                    .child(
                                                        div()
                                                            .w(px(10.))
                                                            .h(px(10.))
                                                            .rounded_full()
                                                            .bg(theme::hex(fg_sw)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(if on {
                                                        t.on_primary_container()
                                                    } else {
                                                        t.on_surface_variant()
                                                    })
                                                    .child(m.label()),
                                            )
                                    }),
                                ),
                            ),
                    )
                    // Section 3 & 4 side-by-side: Hotkeys (Amber + keycaps) & Window Controls (Sky blue)
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .p(px(14.))
                                    .rounded(px(20.))
                                    .bg(t.surface_container())
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(9.))
                                            .child(
                                                div()
                                                    .w(px(28.))
                                                    .h(px(28.))
                                                    .rounded(px(8.))
                                                    .bg(theme::hex_alpha(0xE8B86D, 0x26))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(icon(
                                                        "icons/keyboard.svg",
                                                        px(15.),
                                                        theme::hex(0xE8B86D),
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(t.on_surface())
                                                    .child("Hotkeys"),
                                            ),
                                    )
                                    .child(
                                        div().flex().gap(px(6.)).children(
                                            [
                                                (HotkeyPreset::Asdf, ["A", "S", "D", "F"]),
                                                (HotkeyPreset::Arrows, ["←", "↓", "↑", "→"]),
                                            ]
                                            .into_iter()
                                            .map(|(preset, keys)| {
                                                let on = self.config.hotkeys.preset == preset;
                                                div()
                                                    .id(SharedString::from(format!("hk-{preset:?}")))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.set_hotkey_preset(preset, cx);
                                                    }))
                                                    .cursor_pointer()
                                                    .flex_1()
                                                    .py(px(9.))
                                                    .rounded(px(if on { 16. } else { 12. }))
                                                    .bg(if on {
                                                        theme::hex_alpha(0xE8B86D, 0x2C)
                                                    } else {
                                                        t.surface_high()
                                                    })
                                                    .hover(|s| {
                                                        if on {
                                                            s
                                                        } else {
                                                            s.bg(t.surface_highest())
                                                        }
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .gap(px(4.))
                                                    .children(keys.into_iter().map(|k| {
                                                        div()
                                                            .w(px(24.))
                                                            .h(px(24.))
                                                            .rounded(px(7.))
                                                            .bg(if on {
                                                                theme::hex_alpha(0xE8B86D, 0x35)
                                                            } else {
                                                                t.surface_low()
                                                            })
                                                            .text_size(px(12.))
                                                            .font_weight(FontWeight::EXTRA_BOLD)
                                                            .text_color(if on {
                                                                theme::hex(0xF5D29A)
                                                            } else {
                                                                t.on_surface_variant()
                                                            })
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .child(k)
                                                    }))
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .p(px(14.))
                                    .rounded(px(20.))
                                    .bg(t.surface_container())
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(9.))
                                            .child(
                                                div()
                                                    .w(px(28.))
                                                    .h(px(28.))
                                                    .rounded(px(8.))
                                                    .bg(theme::hex_alpha(0x79B7F2, 0x26))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(icon(
                                                        "icons/window.svg",
                                                        px(15.),
                                                        theme::hex(0x79B7F2),
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(t.on_surface())
                                                    .child("Window Buttons"),
                                            ),
                                    )
                                    .child(
                                        div().flex().gap(px(5.)).children(
                                            [
                                                WindowControlsMode::Auto,
                                                WindowControlsMode::Show,
                                                WindowControlsMode::Hide,
                                            ]
                                            .into_iter()
                                            .map(|wc| {
                                                let on = self.config.window_controls == wc;
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "wc-mode-{wc:?}"
                                                    )))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.set_window_controls(wc, cx);
                                                    }))
                                                    .cursor_pointer()
                                                    .flex_1()
                                                    .h(px(42.))
                                                    .rounded(px(if on { 16. } else { 12. }))
                                                    .bg(if on {
                                                        theme::hex_alpha(0x79B7F2, 0x2E)
                                                    } else {
                                                        t.surface_high()
                                                    })
                                                    .hover(|s| {
                                                        if on {
                                                            s
                                                        } else {
                                                            s.bg(t.surface_highest())
                                                        }
                                                    })
                                                    .text_color(if on {
                                                        theme::hex(0xA4D0F8)
                                                    } else {
                                                        t.on_surface_variant()
                                                    })
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(wc.label())
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    // Footer status
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt(px(2.))
                            .text_size(px(13.))
                            .text_color(t.on_surface_variant())
                            .child(if self.config.ai.has_flux_erase() {
                                "Native Vulkan FLUX.1-Fill ready"
                            } else {
                                "Fast local inpaint active (optional FLUX.1-Fill GGUF in ~/.local/share/atelje/models)"
                            })
                            .child(format!("Atelje {}", env!("CARGO_PKG_VERSION"))),
                    ),
            )
    }
}
