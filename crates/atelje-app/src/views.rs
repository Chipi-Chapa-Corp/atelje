use atelje_core::{
    DocScanMode, HotkeyPreset, PhotoDecision, SourceKind, ThemeMode, VramProfile,
    WindowControlsMode, loupe_crop_rect,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, ScrollDelta, ScrollEvent, SharedString, Window,
    WindowControlArea, div, img, px, relative,
};

use crate::app::{AteljeApp, DarkroomTab, FaderKind, GalleryFilter, MaskBrushMode, ViewMode};
use crate::icons::icon;
use crate::theme::{self, Theme};

impl Render for AteljeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                    if this.dragging_reticle
                        || this.dragging_fader.is_some()
                        || this.dragging_split
                        || this.dragging_pan
                    {
                        this.dragging_reticle = false;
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
                    if this.dragging_pan {
                        this.dragging_pan = false;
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
                        .bottom(px(20.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(18.))
                                .py(px(10.))
                                .rounded_full()
                                .bg(t.surface_highest())
                                .text_color(t.on_surface())
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .shadow(theme::floating_shadow())
                                .child(toast.message),
                        ),
                )
            })
    }
}

impl AteljeApp {
    fn render_header(&self, t: Theme, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_wc = self.config.window_controls.should_show();

        div()
            .h(px(54.))
            .w_full()
            .px(px(14.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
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
                    .gap(px(8.))
                    .when(can_go_up, |el| {
                        el.child(
                            div()
                                .id("folder-up-btn")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.navigate_up_folder(cx);
                                }))
                                .cursor_pointer()
                                .w(px(36.))
                                .h(px(36.))
                                .rounded_full()
                                .bg(t.surface_low())
                                .hover(|s| s.bg(t.surface_high()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("icons/arrow-up.svg", px(16.), t.on_surface())),
                        )
                    })
                    .child(
                        div()
                            .id("source-picker-btn")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.source_menu_open = !this.source_menu_open;
                                this.settings_open = false;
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
                            .h(px(38.))
                            .px(px(14.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .hover(|s| s.bg(t.surface_highest()))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(src_icon, px(17.), t.on_surface()))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child(self.album_name.clone()),
                            )
                            .child(icon("icons/chevron-down.svg", px(14.), t.on_surface_variant())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .child(self.filter_seg(t, GalleryFilter::All, "All".into(), true, false, cx))
                            .child(self.filter_seg(t, GalleryFilter::Stacks, "Stacks".into(), false, false, cx))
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
                let stack_pos = format!("Stack {} / {}", self.active_stack_idx + 1, self.stacks.len().max(1));
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(self.back_pill(t, self.album_name.clone(), ViewMode::Gallery, cx))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.on_surface_variant())
                            .child(stack_pos),
                    )
                    .into_any_element()
            }
            ViewMode::Darkroom => {
                let can_undo = !self.undo_stack.is_empty();
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.back_pill(t, "Gallery".into(), ViewMode::Gallery, cx))
                    .child(
                        div()
                            .id("darkroom-undo-btn")
                            .on_click(cx.listener(|this, _, _, cx| this.undo(cx)))
                            .cursor_pointer()
                            .h(px(36.))
                            .px(px(14.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .hover(|s| s.bg(t.surface_high()))
                            .opacity(if can_undo { 1.0 } else { 0.45 })
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon("icons/undo.svg", px(15.), t.on_surface_variant()))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface_variant())
                                    .child("Undo"),
                            ),
                    )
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
                    .w(px(50.))
                    .h(px(38.))
                    .flex()
                    .items_center()
                    .justify_center();

                btn = if active {
                    btn.rounded_full().bg(t.primary())
                } else {
                    let b = btn.bg(t.surface_low()).hover(|s| s.bg(t.surface_high()));
                    if i == 0 {
                        b.rounded_l(px(19.)).rounded_r(px(9.))
                    } else if i == 3 {
                        b.rounded_l(px(9.)).rounded_r(px(19.))
                    } else {
                        b.rounded(px(9.))
                    }
                };

                btn.child(icon(
                    svg_path,
                    px(18.),
                    if active {
                        t.on_primary()
                    } else {
                        t.on_surface_variant()
                    },
                ))
            }))
    }

    fn render_header_right(&self, t: Theme, show_wc: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
                        .h(px(36.))
                        .px(px(14.))
                        .rounded_full()
                        .bg(t.error_container())
                        .hover(|s| s.opacity(0.92))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("icons/trash.svg", px(15.), t.on_error_container()))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.on_error_container())
                                .child(format!("Trim {dropped_n}")),
                        ),
                )
            })
            .when(self.view == ViewMode::Gallery && !self.stacks.is_empty(), |el| {
                el.child(
                    div()
                        .id("start-cull-btn")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let idx = this
                                .hovered_stack
                                .unwrap_or_else(|| this.first_burst_stack_idx());
                            this.open_cull_at_stack(idx, cx);
                        }))
                        .cursor_pointer()
                        .h(px(38.))
                        .px(px(16.))
                        .rounded_full()
                        .bg(t.primary())
                        .hover(|s| s.opacity(0.92))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_color(t.on_primary())
                                .child("Cull"),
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
                        .w(px(36.))
                        .h(px(36.))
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
                            px(16.),
                            if self.split_compare {
                                t.on_primary_container()
                            } else {
                                t.on_surface_variant()
                            },
                        )),
                )
                .child(
                    div()
                        .id("export-photo-btn")
                        .on_click(cx.listener(|this, _, _, cx| this.export_darkroom_photo(cx)))
                        .cursor_pointer()
                        .h(px(36.))
                        .px(px(15.))
                        .rounded_full()
                        .bg(t.primary())
                        .hover(|s| s.opacity(0.92))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("icons/export.svg", px(15.), t.on_primary()))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_color(t.on_primary())
                                .child("Export"),
                        ),
                )
            })
            .child(
                div()
                    .id("settings-btn")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_open = !this.settings_open;
                        this.source_menu_open = false;
                        cx.notify();
                    }))
                    .cursor_pointer()
                    .w(px(36.))
                    .h(px(36.))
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
                        px(17.),
                        if self.settings_open {
                            t.on_primary_container()
                        } else {
                            t.on_surface_variant()
                        },
                    )),
            )
            .when(show_wc, |el| {
                el.child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(t.surface_high()))
                    .child(
                        div()
                            .id("wc-min")
                            .window_control_area(WindowControlArea::Min)
                            .on_click(|_, window, _| window.minimize_window())
                            .cursor_pointer()
                            .w(px(30.))
                            .h(px(30.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/win-min.svg", px(12.), t.on_surface_variant())),
                    )
                    .child(
                        div()
                            .id("wc-max")
                            .window_control_area(WindowControlArea::Max)
                            .on_click(|_, window, _| window.zoom_window())
                            .cursor_pointer()
                            .w(px(30.))
                            .h(px(30.))
                            .rounded_full()
                            .bg(t.surface_low())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/win-max.svg", px(11.), t.on_surface_variant())),
                    )
                    .child(
                        div()
                            .id("wc-close")
                            .window_control_area(WindowControlArea::Close)
                            .on_click(|_, window, _| window.remove_window())
                            .cursor_pointer()
                            .w(px(30.))
                            .h(px(30.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .hover(|s| s.bg(t.error_container()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/win-close.svg", px(12.), t.on_surface())),
                    )
            })
    }

    fn back_pill(&self, t: Theme, label: String, target: ViewMode, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("back-nav-pill")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.view = target;
                this.split_compare = false;
                cx.notify();
            }))
            .cursor_pointer()
            .h(px(36.))
            .px(px(14.))
            .rounded_full()
            .bg(t.surface_high())
            .hover(|s| s.bg(t.surface_highest()))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(icon("icons/arrow-left.svg", px(15.), t.on_surface()))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.on_surface())
                    .child(label),
            )
    }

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
            .h(px(36.))
            .flex()
            .items_center()
            .text_sm()
            .font_weight(FontWeight::BOLD);

        el = if selected {
            el.px(px(15.))
                .rounded_full()
                .bg(t.primary_container())
                .text_color(t.on_primary_container())
        } else {
            let e = el
                .px(px(13.))
                .bg(t.surface_low())
                .hover(|s| s.bg(t.surface_high()))
                .text_color(t.on_surface_variant());
            if is_first {
                e.rounded_l(px(18.)).rounded_r(px(8.))
            } else if is_last {
                e.rounded_l(px(8.)).rounded_r(px(18.))
            } else {
                e.rounded(px(8.))
            }
        };

        el.child(label)
    }

    // === SCREEN 1: VIRTUALIZED JUSTIFIED STACKED GALLERY WITH SKELETON STREAMING ===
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
                .gap(px(10.))
                .child(icon("icons/sparkles.svg", px(28.), t.primary()))
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.on_surface())
                        .child(self.loading_status.clone()),
                )
                .into_any_element();
        }

        let visible_stacks = self.filtered_stack_indices();
        let has_subfolders = self.source_kind == SourceKind::LocalFolder && !self.subfolders.is_empty();
        if visible_stacks.is_empty() && !has_subfolders {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.))
                .child(icon("icons/folder.svg", px(40.), t.primary()))
                .child(
                    div()
                        .text_lg()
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
                        .h(px(42.))
                        .px(px(22.))
                        .rounded_full()
                        .bg(t.primary())
                        .text_color(t.on_primary())
                        .text_sm()
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("icons/folder.svg", px(17.), t.on_primary()))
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
        let usable_w = (viewport_w - 20.0).max(600.0);
        let target_row_h = 225.0f32;
        let gap = 7.0f32;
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
                let h = row_h.clamp(155.0, 265.0);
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
            let h = ((usable_w - total_gaps) / aspect_sum.max(1.0)).clamp(170.0, 235.0);
            rows.push(GalleryRow {
                y: cur_y,
                height: h,
                tiles: cur_row,
            });
            cur_y += h + gap;
        }

        // Viewport virtualization: only mount visible rows + overscan buffer
        let scroll_y = (-f32::from(self.gallery_scroll.offset().y)).max(0.0);
        let overscan = 480.0f32;
        let vis_top = (scroll_y - overscan).max(0.0);
        let vis_bot = scroll_y + viewport_h + overscan;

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
        let _ = cur_y;
        self.ensure_visible_thumbs_loaded(&visible_photo_ids);

        let streaming = self.stream_total > 0 && self.stream_loaded < self.stream_total;
        let stream_frac = if self.stream_total > 0 {
            (self.stream_loaded as f32 / self.stream_total as f32).clamp(0.02, 1.0)
        } else {
            0.0
        };

        let subfolders = if has_subfolders {
            self.subfolders.clone()
        } else {
            Vec::new()
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .when(streaming, |el| {
                el.child(
                    div()
                        .px(px(14.))
                        .pb(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .h(px(4.))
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
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.on_surface_variant())
                                .child(format!("{} / {}", self.stream_loaded, self.stream_total)),
                        ),
                )
            })
            .child(
                div()
                    .id("gallery-scroll")
                    .track_scroll(&self.gallery_scroll)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(gap))
                    .when(!subfolders.is_empty(), |el| {
                        let cols = ((usable_w / 210.0).floor() as usize).clamp(3, 7);
                        let sub_rows: Vec<Vec<(usize, atelje_core::SubfolderEntry)>> = subfolders
                            .into_iter()
                            .enumerate()
                            .collect::<Vec<_>>()
                            .chunks(cols)
                            .map(|c| c.to_vec())
                            .collect();
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .pb(px(6.))
                                .children(sub_rows.into_iter().enumerate().map(|(r, chunk)| {
                                    div()
                                        .id(SharedString::from(format!("sub-row-{r}")))
                                        .flex()
                                        .gap(px(8.))
                                        .children(chunk.into_iter().map(|(i, sub)| {
                                            let cover = self.subfolder_covers.get(&sub.path).cloned();
                                            let path = sub.path.clone();
                                            let name = sub.name.clone();
                                            let count = sub.photo_count.to_string();
                                            let mut card = div()
                                                .id(SharedString::from(format!("sub-{i}")))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.load_folder(
                                                        path.clone(),
                                                        SourceKind::LocalFolder,
                                                        cx,
                                                    );
                                                }))
                                                .cursor_pointer()
                                                .relative()
                                                .w(px(200.))
                                                .h(px(116.))
                                                .rounded(px(16.))
                                                .overflow_hidden()
                                                .bg(t.surface_high())
                                                .hover(|s| s.opacity(0.92));

                                            if let Some(im) = cover {
                                                card = card.child(
                                                    img(im)
                                                        .size_full()
                                                        .rounded(px(16.))
                                                        .object_fit(ObjectFit::Cover),
                                                );
                                            } else {
                                                card = card.child(
                                                    div()
                                                        .size_full()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(icon(
                                                            "icons/folder.svg",
                                                            px(30.),
                                                            t.on_surface_variant(),
                                                        )),
                                                );
                                            }

                                            card.child(
                                                div()
                                                    .absolute()
                                                    .top(px(8.))
                                                    .right(px(8.))
                                                    .h(px(24.))
                                                    .px(px(9.))
                                                    .rounded_full()
                                                    .bg(t.overlay_dark())
                                                    .text_color(t.on_surface())
                                                    .text_xs()
                                                    .font_weight(FontWeight::EXTRA_BOLD)
                                                    .flex()
                                                    .items_center()
                                                    .child(count),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .bottom_0()
                                                    .left_0()
                                                    .right_0()
                                                    .px(px(10.))
                                                    .py(px(7.))
                                                    .bg(theme::hex_alpha(0x0A0A0C, 0xCC))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(icon(
                                                        "icons/folder.svg",
                                                        px(14.),
                                                        t.primary(),
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(t.on_surface())
                                                            .truncate()
                                                            .child(name),
                                                    ),
                                            )
                                        }))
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
                                    .rounded(px(if is_hovered { 12. } else { 15. }))
                                    .overflow_hidden()
                                    .bg(if thumb.is_some() {
                                        t.surface_container()
                                    } else {
                                        t.surface_high()
                                    })
                                    .cursor_pointer()
                                    .when(all_dropped, |el| el.opacity(0.35))
                                    .when(is_hovered, |el| el.border_2().border_color(t.primary()))
                                    .on_mouse_move(cx.listener(
                                        move |this, ev: &MouseMoveEvent, _, cx| {
                                            let changed_hover = this.hovered_stack != Some(s_idx);
                                            this.hovered_stack = Some(s_idx);
                                            if changed_hover && stack_len > 1 {
                                                this.ensure_stack_thumbs_loaded(s_idx);
                                            }
                                            if stack_len > 1 {
                                                let x_px = f32::from(ev.position.x);
                                                let frac = ((x_px / tile_w.max(1.0)).fract())
                                                    .clamp(0.0, 0.999);
                                                let idx = ((frac * stack_len as f32) as usize)
                                                    .min(stack_len - 1);
                                                if this.skim_frame.get(&s_idx).copied() != Some(idx)
                                                {
                                                    this.skim_frame.insert(s_idx, idx);
                                                    cx.notify();
                                                    return;
                                                }
                                            }
                                            if changed_hover {
                                                cx.notify();
                                            }
                                        },
                                    ))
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
                                            .rounded(px(if is_hovered { 12. } else { 15. }))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                } else {
                                    // Clean M3E tonal skeleton card while streaming
                                    card = card.child(
                                        div()
                                            .size_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .w(px(34.))
                                                    .h(px(34.))
                                                    .rounded_full()
                                                    .bg(t.surface_highest()),
                                            ),
                                    );
                                }

                                if has_issues {
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .top(px(7.))
                                            .left(px(7.))
                                            .w(px(22.))
                                            .h(px(22.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon("icons/scallop.svg", px(22.), t.primary()))
                                            .child(
                                                div().absolute().child(icon(
                                                    "icons/sparkles.svg",
                                                    px(11.),
                                                    t.on_primary(),
                                                )),
                                            ),
                                    );
                                }

                                if stack_len > 1 {
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .top(px(7.))
                                            .right(px(7.))
                                            .h(px(21.))
                                            .px(px(8.))
                                            .rounded_full()
                                            .bg(if is_hovered {
                                                t.primary()
                                            } else {
                                                t.overlay_dark()
                                            })
                                            .text_color(if is_hovered {
                                                t.on_primary()
                                            } else {
                                                t.on_surface()
                                            })
                                            .text_xs()
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .flex()
                                            .items_center()
                                            .child(if is_hovered {
                                                format!("{} / {stack_len}", skim_pos + 1)
                                            } else {
                                                format!("×{stack_len}")
                                            }),
                                    );
                                }

                                if is_kept {
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .bottom(px(7.))
                                            .right(px(7.))
                                            .w(px(22.))
                                            .h(px(22.))
                                            .rounded(px(8.))
                                            .bg(t.tertiary())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(
                                                "icons/check.svg",
                                                px(13.),
                                                t.on_tertiary(),
                                            )),
                                    );
                                }

                                if is_hovered && stack_len > 1 {
                                    let dot_count = stack_len.min(9);
                                    let active_dot = (skim_pos * dot_count) / stack_len;
                                    card = card.child(
                                        div()
                                            .absolute()
                                            .bottom(px(8.))
                                            .left_0()
                                            .right_0()
                                            .flex()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .px(px(7.))
                                                    .py(px(4.))
                                                    .rounded_full()
                                                    .bg(t.overlay_dark())
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(3.))
                                                    .children((0..dot_count).map(|d| {
                                                        let on = d == active_dot;
                                                        div()
                                                            .h(px(4.))
                                                            .w(px(if on { 12. } else { 4. }))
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

    // === SCREEN 2: CULLING TABLE (GEOMETRICALLY EXACT LOUPE + ASDF TRIAGE) ===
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
        let is_solo = stack.len() <= 1;
        let active_idx = self.cull_active_photo_idx().unwrap_or(stack.best_idx);
        let comp_idx = self.cull_compare_photo_idx(stack);
        let hero_img = self
            .cull_hero_img
            .clone()
            .or_else(|| self.thumbs.get(&active_idx).cloned());
        let best_loupe = self
            .cull_best_loupe
            .clone()
            .or_else(|| self.thumbs.get(&stack.best_idx).cloned());
        let comp_loupe = self
            .cull_comp_loupe
            .clone()
            .or_else(|| self.thumbs.get(&comp_idx).cloned());
        let active_photo = &self.photos[active_idx];
        let (fx, fy) = self.loupe_focus;

        // Exact aspect-fit geometry inside the hero pane so reticle matches loupe crop 1:1
        let strip_h = if is_solo { 46.0 } else { 54.0 };
        let pane_w = (viewport_w - 16.0 - 8.0 - 410.0).max(320.0);
        let pane_h = (viewport_h - 48.0 - 8.0 - 8.0 - strip_h).max(260.0);
        let photo_aspect = active_photo.aspect.max(0.2);
        let (disp_w, disp_h) = if pane_w / pane_h > photo_aspect {
            let h = pane_h;
            (h * photo_aspect, h)
        } else {
            let w = pane_w;
            (w, w / photo_aspect)
        };
        let img_origin_x = 8.0 + (pane_w - disp_w) * 0.5;
        let img_origin_y = 48.0 + (pane_h - disp_h) * 0.5;

        let loupe_aspect = if is_solo { 480.0 / 680.0 } else { 480.0 / 360.0 };
        let (u0, v0, uw, vh) = loupe_crop_rect(
            active_photo.width,
            active_photo.height,
            fx,
            fy,
            self.loupe_zoom,
            loupe_aspect,
        );

        div()
            .size_full()
            .px(px(8.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(8.))
                    .child(
                        // Hero pane with exact contain-fitted photo and pixel-accurate reticle
                        div()
                            .id("cull-hero-pane")
                            .relative()
                            .flex_1()
                            .h_full()
                            .rounded(px(18.))
                            .overflow_hidden()
                            .bg(t.surface_container())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_crosshair()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    this.dragging_reticle = true;
                                    let u = (f32::from(ev.position.x) - img_origin_x) / disp_w.max(1.0);
                                    let v = (f32::from(ev.position.y) - img_origin_y) / disp_h.max(1.0);
                                    this.set_loupe_focus(u, v, cx);
                                }),
                            )
                            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                                if this.dragging_reticle {
                                    let u = (f32::from(ev.position.x) - img_origin_x) / disp_w.max(1.0);
                                    let v = (f32::from(ev.position.y) - img_origin_y) / disp_h.max(1.0);
                                    this.set_loupe_focus(u, v, cx);
                                }
                            }))
                            .child(
                                div()
                                    .relative()
                                    .w(px(disp_w))
                                    .h(px(disp_h))
                                    .rounded(px(12.))
                                    .overflow_hidden()
                                    .when_some(hero_img, |el, im| {
                                        el.child(img(im).size_full().object_fit(ObjectFit::Fill))
                                    })
                                    .child(
                                        // Exact 1:1 reticle matching loupe_crop_rect
                                        div()
                                            .absolute()
                                            .left(relative(u0))
                                            .top(relative(v0))
                                            .w(relative(uw))
                                            .h(relative(vh))
                                            .rounded(px(12.))
                                            .border_2()
                                            .border_color(t.primary())
                                            .child(
                                                div()
                                                    .id("loupe-zoom-pill")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cycle_loupe_zoom(cx);
                                                    }))
                                                    .cursor_pointer()
                                                    .absolute()
                                                    .right(px(6.))
                                                    .bottom(px(6.))
                                                    .px(px(7.))
                                                    .py(px(2.))
                                                    .rounded_full()
                                                    .bg(t.primary())
                                                    .text_color(t.on_primary())
                                                    .text_xs()
                                                    .font_weight(FontWeight::EXTRA_BOLD)
                                                    .child(format!(
                                                        "{:.0}×",
                                                        self.loupe_zoom.round()
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(10.))
                                    .left(px(10.))
                                    .h(px(26.))
                                    .px(px(11.))
                                    .rounded_full()
                                    .bg(match active_photo.decision {
                                        PhotoDecision::Kept => t.tertiary_container(),
                                        PhotoDecision::Dropped => t.error_container(),
                                        PhotoDecision::Undecided => t.overlay_dark(),
                                    })
                                    .text_color(match active_photo.decision {
                                        PhotoDecision::Kept => t.on_tertiary_container(),
                                        PhotoDecision::Dropped => t.on_error_container(),
                                        PhotoDecision::Undecided => t.on_surface(),
                                    })
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(format!(
                                        "{}{}/{}",
                                        if active_idx == stack.best_idx {
                                            "★ "
                                        } else {
                                            ""
                                        },
                                        self.active_frame_pos + 1,
                                        stack.len()
                                    )),
                            ),
                    )
                    .child(
                        // Right synchronized comparison loupes (single full-height loupe for solo photo!)
                        div()
                            .w(px(410.))
                            .h_full()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(self.render_loupe_card(
                                t,
                                best_loupe,
                                if is_solo {
                                    format!("Loupe {:.0}×", self.loupe_zoom.round())
                                } else {
                                    "★ #1".into()
                                },
                                true,
                                cx,
                            ))
                            .when(!is_solo, |el| {
                                el.child(self.render_loupe_card(
                                    t,
                                    comp_loupe,
                                    format!(
                                        "#{}",
                                        stack
                                            .photo_indices
                                            .iter()
                                            .position(|&i| i == comp_idx)
                                            .map(|p| p + 1)
                                            .unwrap_or(2)
                                    ),
                                    self.photos[comp_idx].decision == PhotoDecision::Kept,
                                    cx,
                                ))
                            }),
                    ),
            )
            .child(
                // Single-level bottom filmstrip (hidden for solo photos!) + icon-driven triage bar (ASDF)
                div()
                    .h(px(strip_h))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(if is_solo {
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.on_surface_variant())
                            .child(format!("{} × {}", active_photo.width, active_photo.height))
                            .into_any_element()
                    } else {
                        div()
                            .id("cull-strip")
                            .flex_1()
                            .min_w_0()
                            .overflow_x_scroll()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .children(stack.photo_indices.iter().enumerate().map(|(pos, &p_idx)| {
                                let p = &self.photos[p_idx];
                                let cur = pos == self.active_frame_pos;
                                let thumb = self.thumbs.get(&p_idx).cloned();
                                let mut th = div()
                                    .id(SharedString::from(format!("strip-{p_idx}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.active_frame_pos = pos;
                                        this.refresh_cull_loupes(cx);
                                        cx.notify();
                                    }))
                                    .cursor_pointer()
                                    .relative()
                                    .flex_shrink_0()
                                    .w(px(if cur { 50. } else { 42. }))
                                    .h(px(if cur { 50. } else { 42. }))
                                    .rounded(px(if cur { 13. } else { 10. }))
                                    .overflow_hidden()
                                    .bg(t.surface_container())
                                    .when(cur, |el| el.border_2().border_color(t.primary()))
                                    .when(p.decision == PhotoDecision::Dropped, |el| el.opacity(0.3));

                                if let Some(im) = thumb {
                                    th = th.child(
                                        img(im)
                                            .size_full()
                                            .rounded(px(if cur { 13. } else { 10. }))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                }
                                if p.decision != PhotoDecision::Undecided {
                                    th = th.child(
                                        div()
                                            .absolute()
                                            .bottom_0()
                                            .left_0()
                                            .right_0()
                                            .h(px(4.))
                                            .bg(if p.decision == PhotoDecision::Kept {
                                                t.tertiary()
                                            } else {
                                                t.error()
                                            }),
                                    );
                                }
                                th
                            }))
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("cull-keep-btn")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_decision(active_idx, PhotoDecision::Kept, cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(38.))
                                    .px(px(15.))
                                    .rounded_full()
                                    .bg(t.tertiary_container())
                                    .hover(|s| s.opacity(0.92))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icon("icons/check.svg", px(14.), t.on_tertiary_container()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .text_color(t.on_tertiary_container())
                                            .child("Keep"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("cull-drop-btn")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_decision(active_idx, PhotoDecision::Dropped, cx);
                                    }))
                                    .cursor_pointer()
                                    .w(px(38.))
                                    .h(px(38.))
                                    .rounded(px(13.))
                                    .bg(t.error_container())
                                    .hover(|s| s.opacity(0.92))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/x.svg", px(14.), t.on_error_container())),
                            )
                            .child(
                                div()
                                    .id("cull-edit-btn")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_darkroom(active_idx, cx);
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
                                    .child(icon("icons/edit.svg", px(14.), t.on_surface())),
                            )
                            .child(
                                div()
                                    .id("cull-next-btn")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.step_cull_stack(1, cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(38.))
                                    .px(px(15.))
                                    .rounded_full()
                                    .bg(t.primary())
                                    .hover(|s| s.opacity(0.92))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .text_color(t.on_primary())
                                            .child("Next"),
                                    )
                                    .child(icon("icons/arrow-right.svg", px(13.), t.on_primary())),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_loupe_card(
        &self,
        t: Theme,
        image: Option<std::sync::Arc<gpui::RenderImage>>,
        label: String,
        positive: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(SharedString::from(format!("loupe-{label}")))
            .on_click(cx.listener(|this, _, _, cx| this.cycle_loupe_zoom(cx)))
            .cursor_pointer()
            .relative()
            .flex_1()
            .w_full()
            .rounded(px(16.))
            .overflow_hidden()
            .bg(t.surface_container())
            .when_some(image, |el, im| {
                el.child(img(im).size_full().rounded(px(16.)).object_fit(ObjectFit::Cover))
            })
            .child(
                div()
                    .absolute()
                    .top(px(8.))
                    .left(px(8.))
                    .h(px(24.))
                    .px(px(10.))
                    .rounded_full()
                    .bg(if positive {
                        t.tertiary_container()
                    } else {
                        t.overlay_dark()
                    })
                    .text_color(if positive {
                        t.on_tertiary_container()
                    } else {
                        t.on_surface()
                    })
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .flex()
                    .items_center()
                    .child(label),
            )
    }

    // === SCREEN 3 & 4: DARKROOM (ZOOM, PAN, 90° ROTATE, EXACT COORDS, CLEAN UI) ===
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

        // Warm double-exposure picker stack covers when tab is open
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

        let sidebar_w = 264.0f32;
        let header_h = 54.0f32;
        let left_offset = if self.panel_hidden { 10.0 } else { 10.0 + sidebar_w + 10.0 };
        let stage_w = (viewport_w - left_offset - 10.0).max(320.0);
        let stage_h = (viewport_h - header_h - 10.0).max(260.0);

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

        let stage_img = self
            .darkroom_edited
            .clone()
            .or_else(|| self.darkroom_original.clone());
        let is_color_pick = self.darkroom_tab == DarkroomTab::ColorPick;
        let is_mask_click = self.darkroom_tab == DarkroomTab::Tone && (self.mask_tool_active || has_mask);
        let picker_ring_px = (sample_radius as f32 * 2.0 * (disp_w / src_w)).clamp(10.0, 140.0);

        div()
            .size_full()
            .px(px(10.))
            .pb(px(10.))
            .flex()
            .gap(px(10.))
            .when(!self.panel_hidden, |el| {
                el.child(
                    // Clean 264px control column with legible 14px typography
                    div()
                        .w(px(sidebar_w))
                        .h_full()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .when(has_mask, |col| {
                            col.child(
                                div()
                                    .h(px(40.))
                                    .px(px(10.))
                                    .rounded_full()
                                    .bg(t.primary_container())
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .when_some(self.mask_silhouette.clone(), |el, sil| {
                                                el.child(
                                                    div()
                                                        .w(px(22.))
                                                        .h(px(22.))
                                                        .rounded(px(6.))
                                                        .overflow_hidden()
                                                        .child(img(sil).size_full()),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .text_sm()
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
                                            .w(px(26.))
                                            .h(px(26.))
                                            .rounded_full()
                                            .bg(theme::hex_alpha(0x000000, 0x38))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon("icons/x.svg", px(12.), t.on_primary_container())),
                                    ),
                            )
                        })
                        .child(match self.darkroom_tab {
                            DarkroomTab::Tone => self.render_tone_panel(t, photo_idx, cx).into_any_element(),
                            DarkroomTab::ColorPick => self.render_color_pick_panel(t, photo_idx, cx).into_any_element(),
                            DarkroomTab::DoubleExposure => self.render_double_exp_panel(t, photo_idx, cx).into_any_element(),
                            DarkroomTab::CropDoc => self.render_crop_doc_panel(t, photo_idx, cx).into_any_element(),
                        }),
                )
            })
            .child(
                // Interactive stage with exact 1:1 photo rect, wheel zoom, pan, and rotate controls
                div()
                    .id("darkroom-photo-stage")
                    .relative()
                    .flex_1()
                    .h_full()
                    .rounded(px(18.))
                    .overflow_hidden()
                    .bg(t.surface_container())
                    .when(is_color_pick || is_mask_click, |el| el.cursor_crosshair())
                    .when(zoom > 1.01 && !is_color_pick && !is_mask_click, |el| el.cursor_grab())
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
                                this.pan_last_pos = (f32::from(ev.position.x), f32::from(ev.position.y));
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if is_color_pick || is_mask_click {
                                let u = (f32::from(ev.position.x) - img_origin_x) / disp_w.max(1.0);
                                let v = (f32::from(ev.position.y) - img_origin_y) / disp_h.max(1.0);
                                this.handle_stage_click(u, v, cx);
                            } else if this.darkroom_zoom > 1.01 {
                                this.dragging_pan = true;
                                this.pan_last_pos = (f32::from(ev.position.x), f32::from(ev.position.y));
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
                        // Exact photo box (no letterboxing ambiguity!)
                        div()
                            .absolute()
                            .left(px(img_left_local))
                            .top(px(img_top_local))
                            .w(px(disp_w))
                            .h(px(disp_h))
                            .rounded(px(if zoom > 1.01 { 0. } else { 12. }))
                            .overflow_hidden()
                            .when_some(stage_img, |el, im| {
                                el.child(img(im).size_full().object_fit(ObjectFit::Fill))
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
                    // Floating bottom-right canvas pill: Rotate 90° L/R + Zoom - / % / +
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
                                    .id("stage-rot-ccw")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rotate_darkroom_90(-1, cx);
                                    }))
                                    .cursor_pointer()
                                    .w(px(32.))
                                    .h(px(32.))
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
                                    .w(px(32.))
                                    .h(px(32.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/rotate-cw.svg", px(16.), t.on_surface())),
                            )
                            .child(div().w(px(1.)).h(px(18.)).mx(px(3.)).bg(t.surface_highest()))
                            .child(
                                div()
                                    .id("stage-zoom-out")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_darkroom_zoom(0.8, cx);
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
                                    .id("stage-zoom-reset")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_darkroom_view(cx);
                                    }))
                                    .cursor_pointer()
                                    .h(px(32.))
                                    .px(px(10.))
                                    .rounded_full()
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_sm()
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
                                    .w(px(32.))
                                    .h(px(32.))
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
                                                .h(px(40.))
                                                .px(px(18.))
                                                .rounded_l_full()
                                                .rounded_r(px(6.))
                                                .bg(t.primary())
                                                .hover(|s| s.opacity(0.92))
                                                .flex()
                                                .items_center()
                                                .gap(px(7.))
                                                .child(icon("icons/sparkles.svg", px(15.), t.on_primary()))
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::EXTRA_BOLD)
                                                        .text_color(t.on_primary())
                                                        .child(if self.erase_busy { "Erasing…" } else { "Erase" }),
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
                                .child(
                                    div()
                                        .h(px(40.))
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
                                                    this.mask_brush_mode = match this.mask_brush_mode {
                                                        MaskBrushMode::ClickSegment => MaskBrushMode::PaintAdd,
                                                        MaskBrushMode::PaintAdd => MaskBrushMode::PaintSubtract,
                                                        MaskBrushMode::PaintSubtract => MaskBrushMode::ClickSegment,
                                                    };
                                                    cx.notify();
                                                }))
                                                .cursor_pointer()
                                                .h(px(32.))
                                                .px(px(13.))
                                                .rounded_full()
                                                .bg(if self.mask_brush_mode != MaskBrushMode::ClickSegment {
                                                    t.secondary_container()
                                                } else {
                                                    t.surface_high()
                                                })
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(icon("icons/brush.svg", px(14.), t.on_surface()))
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(t.on_surface())
                                                        .child(match self.mask_brush_mode {
                                                            MaskBrushMode::ClickSegment => "Brush",
                                                            MaskBrushMode::PaintAdd => "Brush +",
                                                            MaskBrushMode::PaintSubtract => "Brush −",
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
                                                .h(px(32.))
                                                .px(px(13.))
                                                .rounded_full()
                                                .hover(|s| s.bg(t.surface_highest()))
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(icon("icons/invert.svg", px(14.), t.on_surface()))
                                                .child(
                                                    div()
                                                        .text_sm()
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
                                .absolute()
                                .left(px(14.))
                                .bottom(px(60.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .p(px(6.))
                                .rounded(px(16.))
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
                                        .h(px(38.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon("icons/detail.svg", px(15.), t.primary()))
                                        .child(
                                            div()
                                                .text_sm()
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
                                        .h(px(38.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon("icons/mask.svg", px(15.), t.on_surface_variant()))
                                        .child(
                                            div()
                                                .text_sm()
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

    fn render_tone_panel(&self, t: Theme, photo_idx: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let photo = &self.photos[photo_idx];
        let tone = &photo.recipe.tone;
        let has_mask = photo.recipe.active_mask.is_some();
        let mask_on = self.mask_tool_active;

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(7.))
            .when(!has_mask, |col| {
                col.child(
                    div()
                        .id("tone-mask-tool-btn")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mask_tool_active = !this.mask_tool_active;
                            cx.notify();
                        }))
                        .cursor_pointer()
                        .h(px(40.))
                        .px(px(14.))
                        .rounded_full()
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
                                .gap(px(8.))
                                .child(icon(
                                    "icons/mask.svg",
                                    px(16.),
                                    if mask_on { t.on_primary() } else { t.primary() },
                                ))
                                .child(
                                    div()
                                        .text_sm()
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
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(if mask_on {
                                    t.on_primary()
                                } else {
                                    t.on_surface_variant()
                                })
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
            .child(div().flex_1())
            .children(photo.issues.iter().enumerate().map(|(i, issue)| {
                let ico = match issue.kind {
                    atelje_core::IssueKind::Straighten { .. } => "icons/straighten.svg",
                    atelje_core::IssueKind::DocumentScan => "icons/document.svg",
                    _ => "icons/sparkles.svg",
                };
                div()
                    .id(SharedString::from(format!("assist-{i}")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_issue_fix(i, cx);
                    }))
                    .cursor_pointer()
                    .h(px(40.))
                    .px(px(14.))
                    .rounded_full()
                    .bg(t.surface_container())
                    .hover(|s| s.bg(t.surface_high()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(ico, px(16.), t.primary()))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.primary())
                                    .child(issue.label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.on_surface_variant())
                            .child(issue.detail.clone()),
                    )
            }))
    }

    fn render_color_pick_panel(&self, t: Theme, photo_idx: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let cp = &self.photos[photo_idx].recipe.color_pick;
        let colors = cp.picked_colors.clone();
        let active = !colors.is_empty();
        let rad_norm = ((cp.sample_radius as f32 - 4.0) / 36.0).clamp(0.0, 1.0);
        let tol_norm = ((cp.tolerance - 0.03) / 0.19).clamp(0.0, 1.0);

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.render_fader(
                t,
                FaderKind::ColorRadius,
                "icons/pipette.svg",
                "Picker Radius",
                format!("{} px", cp.sample_radius),
                rad_norm,
                true,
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
                    .text_sm()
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
                        .gap(px(6.))
                        .children(colors.into_iter().enumerate().map(|(i, c)| {
                            div()
                                .id(SharedString::from(format!("picked-c-{i}")))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let list = &mut this.photos[photo_idx].recipe.color_pick.picked_colors;
                                    if i < list.len() {
                                        list.remove(i);
                                    }
                                    this.schedule_darkroom_render(cx);
                                }))
                                .cursor_pointer()
                                .h(px(34.))
                                .px(px(11.))
                                .rounded_full()
                                .bg(t.surface_container())
                                .hover(|s| s.bg(t.surface_high()))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .w(px(16.))
                                        .h(px(16.))
                                        .rounded_full()
                                        .bg(theme::hex(c.to_u32())),
                                )
                                .child(icon("icons/x.svg", px(12.), t.on_surface_variant()))
                        })),
                )
                .child(
                    div()
                        .id("clear-picked-colors")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.photos[photo_idx].recipe.color_pick.picked_colors.clear();
                            this.schedule_darkroom_render(cx);
                        }))
                        .cursor_pointer()
                        .h(px(36.))
                        .px(px(14.))
                        .rounded_full()
                        .bg(t.error_container())
                        .text_color(t.on_error_container())
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child("Clear picked colors"),
                )
            })
    }

    fn render_double_exp_panel(&self, t: Theme, photo_idx: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let de = &self.photos[photo_idx].recipe.double_exp;
        let has_ov = de.overlay_path.is_some();
        let blend_label = de.blend.label();
        let opacity = de.opacity;

        // Explicit 3-column rows (avoids flexbox flex_wrap vertical stretch voids!)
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
            .gap(px(8.))
            .child(
                div()
                    .id("double-exp-blend")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let b = this.photos[photo_idx].recipe.double_exp.blend;
                        this.photos[photo_idx].recipe.double_exp.blend = b.next();
                        this.schedule_darkroom_render(cx);
                    }))
                    .cursor_pointer()
                    .h(px(42.))
                    .px(px(14.))
                    .rounded_full()
                    .bg(t.surface_container())
                    .hover(|s| s.bg(t.surface_high()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("icons/blend.svg", px(17.), t.primary()))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface())
                                    .child("Blend"),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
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
                        .h(px(38.))
                        .px(px(14.))
                        .rounded_full()
                        .bg(t.error_container())
                        .text_color(t.on_error_container())
                        .text_sm()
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
                                    .w(px(82.))
                                    .h(px(82.))
                                    .rounded(px(14.))
                                    .overflow_hidden()
                                    .bg(t.surface_high())
                                    .when(selected, |el| el.border_2().border_color(t.primary()));
                                if let Some(im) = thumb {
                                    item = item.child(
                                        img(im)
                                            .size_full()
                                            .rounded(px(14.))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                }
                                item
                            }))
                    })),
            )
    }

    fn render_crop_doc_panel(&self, t: Theme, photo_idx: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let cd = &self.photos[photo_idx].recipe.crop_doc;
        let rot = cd.rotation_deg;
        let doc_mode = cd.doc_scan;

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("crop-rot-left")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rotate_darkroom_90(-1, cx);
                            }))
                            .cursor_pointer()
                            .flex_1()
                            .h(px(42.))
                            .rounded_full()
                            .bg(t.surface_container())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(7.))
                            .child(icon("icons/rotate-ccw.svg", px(16.), t.on_surface()))
                            .child(
                                div()
                                    .text_sm()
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
                            .h(px(42.))
                            .rounded_full()
                            .bg(t.surface_container())
                            .hover(|s| s.bg(t.surface_high()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(7.))
                            .child(icon("icons/rotate-cw.svg", px(16.), t.on_surface()))
                            .child(
                                div()
                                    .text_sm()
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
                    .children([DocScanMode::Off, DocScanMode::Color, DocScanMode::BlackWhite].into_iter().enumerate().map(|(i, m)| {
                        let on = doc_mode == m;
                        let mut b = div()
                            .id(SharedString::from(format!("doc-{m:?}")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.photos[photo_idx].recipe.crop_doc.doc_scan = m;
                                this.schedule_darkroom_render(cx);
                            }))
                            .cursor_pointer()
                            .flex_1()
                            .h(px(42.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_sm()
                            .font_weight(FontWeight::BOLD);
                        b = if on {
                            b.rounded_full().bg(t.primary()).text_color(t.on_primary())
                        } else {
                            let e = b
                                .bg(t.surface_low())
                                .hover(|s| s.bg(t.surface_high()))
                                .text_color(t.on_surface_variant());
                            if i == 0 {
                                e.rounded_l(px(18.)).rounded_r(px(8.))
                            } else if i == 2 {
                                e.rounded_l(px(8.)).rounded_r(px(18.))
                            } else {
                                e.rounded(px(8.))
                            }
                        };
                        b.child(m.label())
                    })),
            )
    }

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
        let fader_w = 264.0f32;

        div()
            .id(SharedString::from(format!("fader-{kind:?}")))
            .relative()
            .h(px(44.))
            .w_full()
            .rounded(px(15.))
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
                    let x = (f32::from(ev.position.x) - 10.0).clamp(0.0, fader_w);
                    this.set_fader_normalized(kind, x / fader_w, true, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if this.dragging_fader == Some(kind) {
                    let x = (f32::from(ev.position.x) - 10.0).clamp(0.0, fader_w);
                    this.set_fader_normalized(kind, x / fader_w, false, cx);
                }
            }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(relative(pct))
                    .rounded_l(px(15.))
                    .rounded_r(px(5.))
                    .bg(if active {
                        t.primary_container()
                    } else {
                        t.surface_high()
                    }),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .px(px(13.))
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
                                px(17.),
                                if active {
                                    t.on_primary_container()
                                } else {
                                    t.on_surface_variant()
                                },
                            ))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if active {
                                        t.on_primary_container()
                                    } else {
                                        t.on_surface()
                                    })
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(if active {
                                t.on_primary_container()
                            } else {
                                t.on_surface_variant()
                            })
                            .child(value_text),
                    ),
            )
    }

    fn render_split_compare(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let before = self.darkroom_original.clone();
        let after = self.darkroom_edited.clone().or_else(|| before.clone());
        let pos = self.split_pos.clamp(0.05, 0.95);

        div()
            .size_full()
            .px(px(10.))
            .pb(px(10.))
            .child(
                div()
                    .id("split-compare-stage")
                    .relative()
                    .size_full()
                    .rounded(px(18.))
                    .overflow_hidden()
                    .bg(t.surface_container())
                    .cursor_ew_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            this.dragging_split = true;
                            let w = (f32::from(window.viewport_size().width) - 20.0).max(200.0);
                            this.split_pos = ((f32::from(ev.position.x) - 10.0) / w).clamp(0.05, 0.95);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                        if this.dragging_split {
                            let w = (f32::from(window.viewport_size().width) - 20.0).max(200.0);
                            this.split_pos = ((f32::from(ev.position.x) - 10.0) / w).clamp(0.05, 0.95);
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
                                    .w(px(32.))
                                    .h(px(46.))
                                    .rounded_full()
                                    .bg(t.primary())
                                    .text_color(t.on_primary())
                                    .text_xs()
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
                            .top(px(12.))
                            .left(px(12.))
                            .h(px(28.))
                            .px(px(12.))
                            .rounded_full()
                            .bg(t.surface_high())
                            .text_color(t.on_surface())
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .child("Before"),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(12.))
                            .right(px(12.))
                            .h(px(28.))
                            .px(px(12.))
                            .rounded_full()
                            .bg(t.tertiary_container())
                            .text_color(t.on_tertiary_container())
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .child("After"),
                    ),
            )
    }

    // === VISUAL ALBUM PICKER POPOVER (COVER GRID, ZERO TEXT SLOP) ===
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

        // Pair albums into crisp 2-column visual cover rows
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
            .on_click(cx.listener(|this, _, _, cx| {
                this.source_menu_open = false;
                cx.notify();
            }))
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("source-popover")
                    .on_click(|_, _, _| {})
                    .absolute()
                    .top(px(56.))
                    .left(px(14.))
                    .w(px(530.))
                    .p(px(16.))
                    .rounded(px(24.))
                    .bg(t.surface_container())
                    .shadow(theme::dialog_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    // Top action bar: Pictures + Browse Folder + Cloud account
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
                                    .h(px(40.))
                                    .px(px(15.))
                                    .rounded_full()
                                    .bg(t.primary())
                                    .text_color(t.on_primary())
                                    .text_sm()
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
                                    .h(px(40.))
                                    .px(px(14.))
                                    .rounded_full()
                                    .bg(t.surface_high())
                                    .hover(|s| s.bg(t.surface_highest()))
                                    .text_color(t.on_surface())
                                    .text_sm()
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
                                        .h(px(40.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .bg(t.surface_high())
                                        .hover(|s| s.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(icon("icons/cloud.svg", px(16.), t.primary()))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child(label),
                                        ),
                                )
                            })
                            .when(gphotos_connected, |el| {
                                el.child(
                                    div()
                                        .h(px(40.))
                                        .px(px(13.))
                                        .rounded_full()
                                        .bg(t.surface_low())
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(icon("icons/cloud.svg", px(15.), t.primary()))
                                        .child(
                                            div()
                                                .text_xs()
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
                                        .h(px(40.))
                                        .w(px(40.))
                                        .rounded_full()
                                        .bg(t.surface_low())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(0.55)
                                        .child(icon(
                                            "icons/phone.svg",
                                            px(16.),
                                            t.on_surface_variant(),
                                        )),
                                )
                            }),
                    )
                    // Connected phone ADB chips
                    .when(!adb_rows.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(adb_rows.into_iter().map(|(serial, _model, alb)| {
                                    let s = serial.clone();
                                    let a = alb.clone();
                                    div()
                                        .id(SharedString::from(format!("adb-{serial}-{alb}")))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_adb_album(s.clone(), a.clone(), cx);
                                        }))
                                        .cursor_pointer()
                                        .h(px(36.))
                                        .px(px(13.))
                                        .rounded_full()
                                        .bg(t.surface_high())
                                        .hover(|st| st.bg(t.surface_highest()))
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(icon("icons/phone.svg", px(15.), t.primary()))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.on_surface())
                                                .child(alb),
                                        )
                                })),
                        )
                    })
                    // Scrollable visual cover grid: ~/Pictures subfolders + Google Photos albums
                    .child(
                        div()
                            .id("gphotos-album-scroll")
                            .max_h(px(460.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .when(!pic_pairs.is_empty(), |col| {
                                col.children(pic_pairs.into_iter().enumerate().map(|(r, pair)| {
                                    div()
                                        .id(SharedString::from(format!("pic-row-{r}")))
                                        .flex()
                                        .gap(px(8.))
                                        .w_full()
                                        .children(pair.into_iter().map(|(i, sub)| {
                                            let cover = self.pictures_covers.get(&sub.path).cloned();
                                            let path = sub.path.clone();
                                            let name = sub.name.clone();
                                            let count = sub.photo_count.to_string();
                                            let active = self.current_folder.as_ref() == Some(&sub.path);
                                            let mut card = div()
                                                .id(SharedString::from(format!("pic-sub-{i}")))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.load_folder(
                                                        path.clone(),
                                                        SourceKind::LocalFolder,
                                                        cx,
                                                    );
                                                }))
                                                .cursor_pointer()
                                                .relative()
                                                .flex_1()
                                                .min_w_0()
                                                .h(px(108.))
                                                .rounded(px(16.))
                                                .overflow_hidden()
                                                .bg(t.surface_high())
                                                .hover(|s| s.opacity(0.94))
                                                .when(active, |c| c.border_2().border_color(t.primary()));

                                            if let Some(im) = cover {
                                                card = card.child(
                                                    img(im)
                                                        .size_full()
                                                        .rounded(px(16.))
                                                        .object_fit(ObjectFit::Cover),
                                                );
                                            }
                                            card.child(
                                                div()
                                                    .absolute()
                                                    .top(px(8.))
                                                    .right(px(8.))
                                                    .h(px(24.))
                                                    .px(px(9.))
                                                    .rounded_full()
                                                    .bg(t.overlay_dark())
                                                    .text_color(t.on_surface())
                                                    .text_xs()
                                                    .font_weight(FontWeight::EXTRA_BOLD)
                                                    .flex()
                                                    .items_center()
                                                    .child(count),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .bottom_0()
                                                    .left_0()
                                                    .right_0()
                                                    .px(px(11.))
                                                    .py(px(8.))
                                                    .bg(theme::hex_alpha(0x0A0A0C, 0xCC))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(icon("icons/folder.svg", px(14.), t.primary()))
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(t.on_surface())
                                                            .truncate()
                                                            .child(name),
                                                    ),
                                            )
                                        }))
                                }))
                            })
                            .when(gphotos_connected, |col| {
                                col.children(album_pairs.into_iter().enumerate().map(|(r, pair)| {
                                    div()
                                        .id(SharedString::from(format!("gp-row-{r}")))
                                        .flex()
                                        .gap(px(8.))
                                        .w_full()
                                        .children(pair.into_iter().map(|(i, alb)| {
                                            let cover = self.gphotos_covers.get(&alb.media_key).cloned();
                                            let count_str = alb.item_count.to_string();
                                            let title = alb.title.clone();
                                            let active = self.album_name == alb.title
                                                && self.source_kind == SourceKind::GooglePhotos;
                                            let mut card = div()
                                                .id(SharedString::from(format!("gp-alb-{i}")))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_gphotos_album(alb.clone(), cx);
                                                }))
                                                .cursor_pointer()
                                                .relative()
                                                .flex_1()
                                                .min_w_0()
                                                .h(px(114.))
                                                .rounded(px(16.))
                                                .overflow_hidden()
                                                .bg(t.surface_high())
                                                .hover(|s| s.opacity(0.94))
                                                .when(active, |c| c.border_2().border_color(t.primary()));

                                            if let Some(im) = cover {
                                                card = card.child(
                                                    img(im)
                                                        .size_full()
                                                        .rounded(px(16.))
                                                        .object_fit(ObjectFit::Cover),
                                                );
                                            }

                                            card.child(
                                                div()
                                                    .absolute()
                                                    .top(px(8.))
                                                    .right(px(8.))
                                                    .h(px(24.))
                                                    .px(px(9.))
                                                    .rounded_full()
                                                    .bg(t.overlay_dark())
                                                    .text_color(t.on_surface())
                                                    .text_xs()
                                                    .font_weight(FontWeight::EXTRA_BOLD)
                                                    .flex()
                                                    .items_center()
                                                    .child(count_str),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .bottom_0()
                                                    .left_0()
                                                    .right_0()
                                                    .px(px(11.))
                                                    .py(px(8.))
                                                    .bg(theme::hex_alpha(0x0A0A0C, 0xCC))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(icon("icons/cloud.svg", px(14.), t.primary()))
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(t.on_surface())
                                                            .truncate()
                                                            .child(title),
                                                    ),
                                            )
                                        }))
                                }))
                            }),
                    )
                    // Compact recent local folders strip
                    .when(!recent_rows.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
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
                                        .h(px(34.))
                                        .px(px(12.))
                                        .rounded_full()
                                        .bg(t.surface_low())
                                        .hover(|s| s.bg(t.surface_high()))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(icon(
                                            "icons/folder.svg",
                                            px(14.),
                                            t.on_surface_variant(),
                                        ))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.on_surface_variant())
                                                .child(name),
                                        )
                                })),
                        )
                    }),
            )
    }

    // === SETTINGS MODAL (VRAM PROFILES, THEME, ASDF HOTKEYS, CSD) ===
    fn render_settings_modal(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("settings-backdrop")
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings_open = false;
                cx.notify();
            }))
            .absolute()
            .inset_0()
            .bg(theme::hex_alpha(0x0B0A09, 0xA8))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("settings-dialog")
                    .on_click(|_, _, _| {})
                    .w(px(580.))
                    .p(px(24.))
                    .rounded(px(26.))
                    .bg(t.surface_low())
                    .shadow(theme::dialog_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::EXTRA_BOLD)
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
                                    .w(px(34.))
                                    .h(px(34.))
                                    .rounded_full()
                                    .bg(t.surface_high())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/x.svg", px(15.), t.on_surface())),
                            ),
                    )
                    // GPU & VRAM Profile
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.on_surface_variant())
                                            .child("GPU Memory"),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.tertiary())
                                            .child(format!("{} ({:.0} GB)", self.gpu.name, self.gpu.vram_gb)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .children([VramProfile::Lazy, VramProfile::Hybrid, VramProfile::Speed].into_iter().map(|p| {
                                        let on = self.config.vram_profile == p;
                                        div()
                                            .id(SharedString::from(format!("vram-{p:?}")))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_vram_profile(p, cx);
                                            }))
                                            .cursor_pointer()
                                            .flex_1()
                                            .h(px(40.))
                                            .rounded(px(if on { 20. } else { 12. }))
                                            .bg(if on {
                                                t.tertiary_container()
                                            } else {
                                                t.surface_high()
                                            })
                                            .text_color(if on {
                                                t.on_tertiary_container()
                                            } else {
                                                t.on_surface_variant()
                                            })
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(p.label())
                                    })),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(t.on_surface_variant())
                                    .child(self.config.vram_profile.description()),
                            ),
                    )
                    // Theme Mode
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface_variant())
                                    .child("Theme"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .children([
                                        ThemeMode::MonoChalk,
                                        ThemeMode::RoseSilk,
                                        ThemeMode::NordicSage,
                                        ThemeMode::StudioLight,
                                        ThemeMode::DynamicDark,
                                    ].into_iter().map(|m| {
                                        let on = self.config.theme_mode == m;
                                        div()
                                            .id(SharedString::from(format!("theme-{m:?}")))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_theme_mode(m, cx);
                                            }))
                                            .cursor_pointer()
                                            .flex_1()
                                            .h(px(40.))
                                            .rounded(px(if on { 20. } else { 12. }))
                                            .bg(if on { t.primary_container() } else { t.surface_high() })
                                            .text_color(if on {
                                                t.on_primary_container()
                                            } else {
                                                t.on_surface_variant()
                                            })
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(m.label())
                                    })),
                            ),
                    )
                    // Hotkeys & Window Controls
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface_variant())
                                    .child("Hotkeys"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .children([HotkeyPreset::Asdf, HotkeyPreset::Arrows].into_iter().map(|preset| {
                                        let on = self.config.hotkeys.preset == preset;
                                        div()
                                            .id(SharedString::from(format!("hk-{preset:?}")))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_hotkey_preset(preset, cx);
                                            }))
                                            .cursor_pointer()
                                            .flex_1()
                                            .h(px(40.))
                                            .rounded(px(if on { 20. } else { 12. }))
                                            .bg(if on { t.primary_container() } else { t.surface_high() })
                                            .text_color(if on {
                                                t.on_primary_container()
                                            } else {
                                                t.on_surface_variant()
                                            })
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(preset.label())
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_surface_variant())
                                    .child("Window Controls"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .children([
                                        WindowControlsMode::Auto,
                                        WindowControlsMode::Show,
                                        WindowControlsMode::Hide,
                                    ].into_iter().map(|wc| {
                                        let on = self.config.window_controls == wc;
                                        div()
                                            .id(SharedString::from(format!("wc-mode-{wc:?}")))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_window_controls(wc, cx);
                                            }))
                                            .cursor_pointer()
                                            .flex_1()
                                            .h(px(40.))
                                            .rounded(px(if on { 20. } else { 12. }))
                                            .bg(if on { t.primary_container() } else { t.surface_high() })
                                            .text_color(if on {
                                                t.on_primary_container()
                                            } else {
                                                t.on_surface_variant()
                                            })
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(wc.label())
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt(px(4.))
                            .text_sm()
                            .text_color(t.on_surface_variant())
                            .child(if self.config.ai.has_flux_erase() {
                                "Native Vulkan FLUX.1-Fill ready"
                            } else {
                                "Fast local inpaint active (add FLUX.1-Fill GGUF in ~/.local/share/atelje/models)"
                            })
                            .child(format!("Atelje {}", env!("CARGO_PKG_VERSION"))),
                    ),
            )
    }
}
