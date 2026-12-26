use crate::beatgrid::Grid;
use crate::looper_pack::{LooperPack, PackEntry};
use crate::performer;
use crate::telemetry::{DeckUpdate, LibrarySnapshot, LibrarySort, LibraryUpdate};
use crate::track_comments::TrackComments;
use encdr_skia::{
    Canvas, Color, Data, Font, FontMgr, FontStyle, Image, Paint, PaintStyle, PathBuilder, RRect, Rect,
    RuntimeEffect, SkiaDualScreenView, SkiaGpuContext, Typeface,
};
use std::{collections::HashMap, sync::{Arc, OnceLock}};
use std::time::{Duration, Instant};

const SCREEN_W: f32 = 480.0;
const SCREEN_H: f32 = 272.0;
const DETAIL_WINDOWS: [f64; 5] = [3.0, 6.0, 12.0, 24.0, 48.0];
const OVERVIEW_TOP: f32 = 88.0;
const OVERVIEW_HEIGHT: f32 = 27.0;
const DETAIL_TOP: f32 = SCREEN_H / 2.0;
const DETAIL_BOTTOM: f32 = SCREEN_H;
const DETAIL_HEIGHT: f32 = DETAIL_BOTTOM - DETAIL_TOP;
const DETAIL_CENTER: f32 = (DETAIL_TOP + DETAIL_BOTTOM) / 2.0;
/// Playhead position across the detail waveform (0.5 = centre). 0.3 = 20% left of centre.
const PLAYHEAD_FRACTION: f64 = 0.3;
const PLAYHEAD_X: f32 = SCREEN_W * PLAYHEAD_FRACTION as f32;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DeckAdjustment {
    Bpm,
    Key,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LibraryWait {
    /// Ask djay to send the current list again.
    AskAgain,
}

pub struct ScreenState {
    pub browser_screens: [bool; 2],
    pub browser_sort_menu: [bool; 2],
    pub browser_sort: LibrarySort,
    pub load_warnings: [bool; 2],
    pub loop_overlays: [bool; 2],
    pub deck_adjustment: [Option<DeckAdjustment>; 2],
    detail_zoom: [usize; 2],
    pub decks: [DeckUpdate; 4],
    pub deck_covers: [Option<Image>; 4],
    pub performer_decks: [performer::DeckDisplay; 4],
    pub performer_palette: Option<Box<[[u8; 3]; 256]>>,
    pub active_decks: [usize; 2],
    pub library: LibrarySnapshot,
    browser_artwork: HashMap<u32, Image>,
    row_covers: HashMap<u32, Image>,
    playlist_highlight: Option<u32>,
    folder_step_in_flight: Option<u32>,
    /// When the in-flight folder step was sent; djay sometimes drops the first step
    /// right after opening a folder, so an unconfirmed step is retried.
    folder_step_sent_at: Option<Instant>,
    /// Row djay reported when the in-flight step was sent, and whether it was already retried.
    folder_step_from: Option<u32>,
    folder_step_retried: bool,
    leaving_library_count: Option<Option<u64>>,
    library_count_before_title: bool,
    opening_playlist: bool,
    library_settle_until: Option<Instant>,
    /// When the bridge started waiting for djay to show a newly opened list.
    library_wait_started: Option<Instant>,
    library_wait_nudged_at: Option<Instant>,
    /// Last Browse knob turn, to resync the S8 list with djay once the knob rests.
    last_browse_turn: Option<Instant>,
    pub track_comments: TrackComments,
    /// Looper page (0-based) per side while that side's pads are in Looper mode.
    pub looper_screens: [Option<u8>; 2],
    /// djay Looper track volumes (0–1), once known from the faders or djay's feedback.
    pub looper_volumes: [Option<f32>; 8],
    /// Playing loops per Looper track, one bit per sample (bit 0 = loop 1).
    pub looper_playing: [u8; 8],
    /// djay's active Looper pack, once read from djay's files.
    pub looper_pack: Option<Arc<LooperPack>>,
    /// Physical Looper fader positions not yet caught up with the volume (soft takeover).
    pub looper_ghosts: [Option<f32>; 8],
    /// Looper packs on this Mac, and the highlighted one per side while the pack picker is open.
    pub looper_pack_list: Vec<PackEntry>,
    pub looper_pack_picker: [Option<usize>; 2],
    /// Decks C/D beat grids from djay's analysis files.
    pub performer_grids: [Option<Arc<Grid>>; 4],
}

pub struct ScreenPair {
    view: SkiaDualScreenView,
}

impl Default for ScreenState {
    fn default() -> Self {
        Self {
            browser_screens: [false; 2],
            browser_sort_menu: [false; 2],
            browser_sort: LibrarySort::default(),
            load_warnings: [false; 2],
            loop_overlays: [false; 2],
            deck_adjustment: [None; 2],
            detail_zoom: [2; 2],
            decks: std::array::from_fn(|_| DeckUpdate::default()),
            deck_covers: std::array::from_fn(|_| None),
            performer_decks: std::array::from_fn(|_| performer::DeckDisplay::default()),
            performer_palette: None,
            active_decks: [0, 1],
            library: LibrarySnapshot::default(),
            browser_artwork: HashMap::new(),
            row_covers: HashMap::new(),
            playlist_highlight: None,
            folder_step_in_flight: None,
            folder_step_sent_at: None,
            folder_step_from: None,
            folder_step_retried: false,
            leaving_library_count: None,
            library_count_before_title: false,
            opening_playlist: false,
            library_settle_until: None,
            library_wait_started: None,
            library_wait_nudged_at: None,
            last_browse_turn: None,
            track_comments: TrackComments::default(),
            looper_screens: [None; 2],
            looper_volumes: [None; 8],
            looper_playing: [0; 8],
            looper_pack: None,
            looper_ghosts: [None; 8],
            looper_pack_list: Vec::new(),
            looper_pack_picker: [None; 2],
            performer_grids: std::array::from_fn(|_| None),
        }
    }
}

impl ScreenState {
    pub fn has_track_list(&self) -> bool {
        !self.library_navigation_pending() && self.library.rows.iter().any(|row| row.kind == "Track")
    }

    pub fn refresh_sorted_library(&mut self) {
        self.playlist_highlight = None;
        self.folder_step_in_flight = None;
        self.library.rows.clear();
        self.row_covers.clear();
    }

    pub fn browser_cover(&self, row: u32) -> Option<Image> {
        self.row_covers.get(&row).cloned()
    }

    pub fn update_browser_artwork(&mut self, index: u32, bytes: &[u8]) {
        if let Some(image) = Image::from_encoded(Data::new_copy(bytes)) {
            let Ok(mut surface) = SkiaGpuContext::cpu().create_surface(25, 25) else { return };
            surface.canvas().clear(Color::TRANSPARENT);
            draw_cover(surface.canvas(), &image, Rect::from_wh(25.0, 25.0));
            let cover = surface.image_snapshot();
            self.browser_artwork.insert(index, cover.clone());
            for row in &self.library.rows {
                if row.art_index == Some(index) {
                    self.row_covers.entry(row.id).or_insert_with(|| cover.clone());
                }
            }
        } else {
            self.browser_artwork.remove(&index);
        }
    }

    pub fn update_library(&mut self, mut update: LibraryUpdate) {
        let title_changed = update.title.as_ref().is_some_and(|title| *title != self.library.title);
        if let Some(old_count) = self.leaving_library_count {
            // Once the bridge has asked djay to send the list again, accept what it sends
            // even with the same title and count (e.g. a folder with as many items as the
            // list before it), instead of waiting for a change that never comes.
            let asked_again = self.library_wait_nudged_at.is_some() && update.row_count.is_some();
            if !asked_again && !title_changed && !update.row_count.is_some_and(|count| Some(count) != old_count) {
                return;
            }
            self.leaving_library_count = None;
            self.library_wait_started = None;
            self.library_count_before_title = !title_changed && update.row_count.is_some();
            if !self.opening_playlist {
                self.library_settle_until = Some(Instant::now() + Duration::from_millis(150));
            }
        }
        if title_changed {
            if std::mem::take(&mut self.library_count_before_title) {
                // The new count can arrive before the new title. Keep it
                // when the title change invalidates the previous snapshot.
                update.row_count = update.row_count.or(self.library.row_count);
                update.selected = update.selected.or(self.library.selected);
                if self.opening_playlist && update.rows.is_empty()
                    && self.library.rows.iter().all(|row| row.kind == "Track")
                {
                    update.rows = std::mem::take(&mut self.library.rows);
                }
            }
            self.row_covers.clear();
        }
        if let Some(count) = update.row_count {
            self.row_covers.retain(|id, _| u64::from(*id) < count);
        }
        for row in &update.rows {
            let same_track = self.library.row(row.id).is_some_and(|old| {
                old.kind == row.kind
                    && old.title == row.title
                    && old.artist == row.artist
                    && (row.art_index.is_none() || old.art_index == row.art_index)
            });
            if !same_track {
                self.row_covers.remove(&row.id);
            }
            if let Some(cover) = row.art_index.and_then(|index| self.browser_artwork.get(&index)) {
                self.row_covers.entry(row.id).or_insert_with(|| cover.clone());
            }
        }
        let list_changed = title_changed
            || update.row_count.is_some_and(|count| {
                self.library.row_count.is_some_and(|old_count| old_count != count)
            });
        if list_changed {
            self.folder_step_in_flight = None;
            self.playlist_highlight = None;
        } else if let Some(row) = update.selected
            && let Some(expected) = self.folder_step_in_flight
        {
            let between = self.library.selected.is_some_and(|previous| {
                (previous.min(expected)..=previous.max(expected)).contains(&row)
            });
            if row == expected {
                self.folder_step_in_flight = None;
            } else if !between {
                self.folder_step_in_flight = None;
                self.playlist_highlight = None;
            }
        }
        if self.folder_step_in_flight.is_none()
            && update.selected.is_some_and(|row| self.playlist_highlight == Some(row))
        {
            self.playlist_highlight = None;
        }
        self.library.apply(update);
    }

    pub fn await_library_navigation(&mut self, opening_playlist: bool) {
        self.browser_sort_menu = [false; 2];
        self.playlist_highlight = None;
        self.folder_step_in_flight = None;
        if self.leaving_library_count.is_none() {
            self.leaving_library_count = Some(self.library.row_count);
            self.library_wait_started = Some(Instant::now());
            self.library_wait_nudged_at = None;
        }
        self.library_settle_until = None;
        self.library_count_before_title = false;
        self.opening_playlist = opening_playlist;
        self.library.row_count = None;
        self.library.selected = None;
        self.library.rows.clear();
        self.row_covers.clear();
    }

    pub fn advance_playlist_highlight(&mut self, steps: i32) -> u32 {
        self.last_browse_turn = Some(Instant::now());
        if self.library_navigation_pending() {
            return 0;
        }
        let Some(count) = self.library.row_count else { return 0 };
        let Some(last) = count.checked_sub(1) else { return 0 };
        let Some(selected) = self.playlist_highlight.or(self.library.selected)
            .filter(|&row| u64::from(row) <= last)
        else {
            return 0;
        };

        // Use the last requested row while djay is catching up, so a fast turn
        // or a turn on the other deck cannot overshoot the current list.
        let last = u32::try_from(last).unwrap_or(u32::MAX);
        let first = u32::from(self.library.is_current_folder_header(0));
        let last = if last > 0 && self.library.is_current_folder_header(last) {
            last - 1
        } else {
            last
        };
        if first > last {
            return 0;
        }
        let next = selected.saturating_add_signed(steps).clamp(first, last);
        if (steps > 0 && next <= selected) || (steps < 0 && next >= selected) || steps == 0 {
            return 0;
        }
        self.playlist_highlight = Some(next);
        selected.abs_diff(next)
    }

    /// Once the Browse knob has rested, makes the S8 list match the row djay reports.
    /// djay can drop a step while it is busy, which left the two lists apart.
    pub fn resync_browse(&mut self) -> bool {
        const REST: Duration = Duration::from_millis(900);
        if self.library_navigation_pending()
            || !self.last_browse_turn.is_some_and(|turn| turn.elapsed() >= REST)
        {
            return false;
        }
        let Some(highlight) = self.playlist_highlight else { return false };
        let Some(selected) = self.library.selected else { return false };
        if highlight == selected {
            self.playlist_highlight = None;
            return false;
        }
        // Folder lists keep stepping toward the target; give them time to arrive.
        if !self.has_track_list()
            && (self.folder_step_in_flight.is_some()
                || !self.last_browse_turn.is_some_and(|turn| turn.elapsed() >= REST * 3))
        {
            return false;
        }
        tracing::debug!(target: "s8_browse", highlight, selected, "S8 list out of sync with djay; following djay");
        self.playlist_highlight = None;
        self.folder_step_in_flight = None;
        true
    }

    pub fn browser_highlight(&self) -> Option<u32> {
        self.playlist_highlight.or(self.library.selected)
            .filter(|&row| !self.library.is_current_folder_header(row))
    }

    pub fn next_folder_scroll(&mut self) -> Option<i32> {
        const STEP_RETRY: std::time::Duration = std::time::Duration::from_millis(500);
        let mut retry = false;
        if self.folder_step_in_flight.is_some()
            && self.folder_step_sent_at.is_some_and(|sent| sent.elapsed() >= STEP_RETRY)
        {
            if self.library.selected == self.folder_step_from && !self.folder_step_retried {
                // djay ignored the step completely (it can drop one while a folder is
                // still loading): send it once more.
                tracing::debug!(target: "s8_browse", expected = ?self.folder_step_in_flight, confirmed = ?self.library.selected, "Folder step ignored; retrying once");
                self.folder_step_in_flight = None;
                retry = true;
            } else if self.folder_step_sent_at.is_some_and(|sent| sent.elapsed() >= STEP_RETRY * 4) {
                // djay moved part of the way, or the retry was not confirmed either:
                // stop waiting, without sending more, and follow djay from here.
                tracing::debug!(target: "s8_browse", expected = ?self.folder_step_in_flight, confirmed = ?self.library.selected, "Folder step not confirmed; following djay");
                self.folder_step_in_flight = None;
                self.playlist_highlight = None;
                return None;
            }
        }
        if self.library_navigation_pending() || self.folder_step_in_flight.is_some() {
            return None;
        }
        let current = self.library.selected?;
        let target = self.playlist_highlight?;
        let direction = match target.cmp(&current) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => return None,
            std::cmp::Ordering::Greater => 1,
        };
        let count = self.library.row_count?;
        let first = u32::from(self.library.is_current_folder_header(0));
        let last = u32::try_from(count.checked_sub(1)?).unwrap_or(u32::MAX);
        let last = last.saturating_sub(u32::from(self.library.is_current_folder_header(last)));
        let next = current.checked_add_signed(direction)?;
        if !(first..=last).contains(&next) {
            self.playlist_highlight = None;
            return None;
        }

        // Keep the last three rows in either direction on single-step
        // confirmation. Batch only through rows we know are in this list.
        let distance_to_edge = if direction > 0 {
            last.saturating_sub(current)
        } else {
            current.saturating_sub(first)
        };
        let limit = current.abs_diff(target).min(distance_to_edge.saturating_sub(3).clamp(1, 8));
        let count = (1..=limit)
            .map_while(|step| current.checked_add_signed(direction * step as i32))
            .take_while(|&row| self.library.row(row).is_some())
            .count() as i32;
        if count == 0 {
            return None;
        }
        let steps = count * direction;
        self.folder_step_in_flight = current.checked_add_signed(steps);
        self.folder_step_sent_at = Some(Instant::now());
        self.folder_step_from = Some(current);
        self.folder_step_retried = retry;
        Some(steps)
    }

    pub fn next_uncached_folder_row(&self) -> Option<u32> {
        let current = self.library.selected?;
        let target = self.playlist_highlight?;
        let next = if target > current {
            current.checked_add(1)?
        } else if target < current {
            current.checked_sub(1)?
        } else {
            return None;
        };
        (self.library.row(next).is_none()).then_some(next)
    }

    /// What to do while "Opening list…" has waited too long for djay.
    pub fn library_wait_action(&mut self) -> Option<LibraryWait> {
        let started = self.library_wait_started?;
        // Ask djay to send the opened list again every 2 seconds while it is slow.
        // The bridge keeps waiting (Back still works) instead of showing an empty list.
        if self.library_wait_nudged_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
            && started.elapsed() >= Duration::from_millis(1200)
        {
            self.library_wait_nudged_at = Some(Instant::now());
            return Some(LibraryWait::AskAgain);
        }
        None
    }

    fn library_navigation_pending(&self) -> bool {
        self.leaving_library_count.is_some()
            || self.library_settle_until.is_some_and(|until| {
                self.library.row_count.is_none() || Instant::now() < until
            })
    }

    pub fn toggle_adjustment(&mut self, deck: usize, mode: DeckAdjustment) {
        if !self.browser_screens[deck] {
            let adjustment = &mut self.deck_adjustment[deck];
            *adjustment = (*adjustment != Some(mode)).then_some(mode);
        }
    }

    pub fn adjust_detail_zoom(&mut self, deck: usize, step: isize) {
        let zoom = &mut self.detail_zoom[deck];
        *zoom = zoom
            .saturating_add_signed(step)
            .min(DETAIL_WINDOWS.len() - 1);
    }

    pub fn create_views(
        encdr: &encdr::Encdr,
        device: encdr::core::event::DeviceId,
    ) -> Result<ScreenPair, String> {
        Ok(ScreenPair {
            view: SkiaDualScreenView::for_device(encdr, device)?,
        })
    }

    pub fn draw(&self, views: &mut ScreenPair, encdr: &encdr::Encdr) -> Result<(), String> {
        let highlighted_row = self.browser_highlight();
        views.view.draw(encdr, |canvas| {
            canvas.clear(Color::from_rgb(8, 11, 14));
            for i in 0..2 {
                let x = i as f32 * SCREEN_W;
                canvas.save();
                canvas.translate((x, 0.0));
                canvas.clip_rect(Rect::from_wh(SCREEN_W, SCREEN_H), None, None);
                if self.browser_screens[i] {
                    if self.library_navigation_pending() {
                        fill(canvas, 0.0, 0.0, SCREEN_W, SCREEN_H, Color::from_rgb(12, 16, 20));
                        draw_value_overlay(canvas, "Opening list…", None);
                    } else {
                        draw_browser(canvas, self.active_decks[i], &self.library, highlighted_row, &self.row_covers, self.browser_sort);
                        if self.browser_sort_menu[i] {
                            draw_browser_sort(canvas, self.browser_sort);
                        }
                    }
                    if self.load_warnings[i] {
                        draw_load_warning(canvas);
                    }
                } else if let Some(page) = self.looper_screens[i] {
                    draw_looper(canvas, i, page, &self.looper_volumes, &self.looper_ghosts, &self.looper_playing, self.looper_pack.as_deref());
                    if let Some(selected) = self.looper_pack_picker[i] {
                        draw_pack_picker(canvas, &self.looper_pack_list, selected, self.looper_pack.as_deref());
                    }
                } else {
                    let index = self.active_decks[i];
                    let deck = &self.decks[index];
                    let comment = self
                        .track_comments
                        .get(deck.title.as_deref(), deck.artist.as_deref());
                    draw_deck(
                        canvas,
                        index,
                        deck,
                        self.deck_covers[index].as_ref(),
                        &self.performer_decks[index],
                        self.performer_palette.as_deref(),
                        DETAIL_WINDOWS[self.detail_zoom[i]],
                        comment,
                        self.performer_grids[index].as_ref().filter(|grid| deck.title.as_deref() == Some(grid.title.as_str())).map(|grid| grid.as_ref()),
                    );
                    if let Some(mode) = self.deck_adjustment[i] {
                        let (label, offset) = match mode {
                            DeckAdjustment::Bpm => {
                                let performer = &self.performer_decks[index];
                                let bpm = displayed_bpm(deck, performer);
                                let percent = displayed_bpm_percent(deck, performer);
                                (
                                    bpm.map(|bpm| format!("{bpm:.1}")),
                                    bpm.zip(percent).map(|(bpm, percent)| {
                                        let initial = bpm / (1.0 + percent / 100.0);
                                        let tenths = (bpm * 10.0).round() - (initial * 10.0).round();
                                        format!("{:+.1} BPM  ({percent:+.2}%)", tenths / 10.0)
                                    }),
                                )
                            }
                            DeckAdjustment::Key => (
                                deck.key.as_deref().map(open_key),
                                deck.key_offset
                                    .map(|offset| format!("{offset:+} semitones")),
                            ),
                        };
                        draw_value_overlay(
                            canvas,
                            label.as_deref().unwrap_or("—"),
                            offset.as_deref(),
                        );
                    } else if self.loop_overlays[i] {
                        // djay's loop label comes with SYSTEM ONE telemetry (decks A/B with a
                        // track). Decks C/D get it from the PERFORMER loop; otherwise show a dash
                        // so touching the knob always answers.
                        let performer = &self.performer_decks[self.active_decks[i]];
                        let label = deck
                            .loop_label
                            .clone()
                            .filter(|label| !label.is_empty())
                            .or_else(|| performer_loop_label(performer))
                            .unwrap_or_else(|| "Loop —".into());
                        draw_value_overlay(canvas, &label, None);
                    }
                }
                canvas.restore();
            }
        })
    }
}

/// Loop length in beats from a PERFORMER loop and the deck tempo ("4", "1/2").
fn performer_loop_label(deck: &performer::DeckDisplay) -> Option<String> {
    let (start, end) = deck.loop_ms?;
    let (bpm, _) = deck.tempo?;
    let beats = f64::from(end - start) / 1000.0 * bpm / 60.0;
    if !(beats.is_finite() && beats > 0.0) {
        return None;
    }
    let exponent = beats.log2().round();
    if (beats - 2f64.powf(exponent)).abs() > 0.1 * beats {
        return Some(format!("{beats:.1}"));
    }
    Some(if exponent >= 0.0 {
        format!("{}", 2f64.powf(exponent) as u32)
    } else {
        format!("1/{}", 2f64.powf(-exponent) as u32)
    })
}

fn paint(color: Color) -> Paint {
    let mut p = Paint::default();
    p.set_color(color);
    p.set_anti_alias(true);
    p
}

fn fill(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, color: Color) {
    canvas.draw_rect(Rect::from_xywh(x, y, w, h), &paint(color));
}

fn waveform_paint(color: Color) -> Paint {
    thread_local! {
        static WAVEFORM_PAINT: Paint = {
            let mut p = paint(Color::WHITE);
            let effect = RuntimeEffect::make_for_color_filter(
                "
                half4 main(half4 rgba) {
                    half weight = smoothstep(0.04, 0.23, rgba.r - rgba.b)
                                * smoothstep(0.12, 0.35, rgba.r - rgba.g);
                    rgba.b -= 0.85 * weight * max(rgba.b - rgba.g, 0.0);
                    half green = smoothstep(0.08, 0.30, rgba.g - max(rgba.r, rgba.b));
                    rgba.rb *= 1.0 - 0.35 * green;
                    return rgba;
                }
                ",
                None,
            ).expect("compiling waveform color correction");
            p.set_color_filter(effect.make_color_filter(Data::new_empty(), None));
            p
        };
    }
    WAVEFORM_PAINT.with(|base| {
        let mut p = base.clone();
        p.set_color(color);
        p
    })
}

fn draw_waveform_image(canvas: &Canvas, image: &Image, rect: Rect) {
    canvas.draw_image_rect(image, None, rect, &waveform_paint(Color::WHITE));
}

fn fill_waveform(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, color: Color) {
    canvas.draw_rect(Rect::from_xywh(x, y, w, h), &waveform_paint(color));
}

#[cfg(test)]
#[test]
fn waveform_correction_saturates_red_and_green() {
    let mut surface = SkiaGpuContext::cpu().create_surface(6, 1).unwrap();
    let source = [
        [245, 45, 105], [35, 100, 220], [160, 45, 220],
        [110, 215, 90], [215, 220, 40], [40, 220, 215],
    ];
    for (index, &[r, g, b]) in source.iter().enumerate() {
        fill_waveform(surface.canvas(), index as f32, 0.0, 1.0, 1.0, Color::from_rgb(r, g, b));
    }
    let info = encdr_skia::ImageInfo::new(
        (6, 1), encdr_skia::ColorType::RGBA8888, encdr_skia::AlphaType::Unpremul, None,
    );
    let mut rgba = [0; 24];
    assert!(surface.read_pixels(&info, &mut rgba, 24, (0, 0)));
    assert_eq!(&rgba[..2], &[245, 45]);
    assert!((45..=65).contains(&rgba[2]));
    assert_eq!(&rgba[4..12], &[35, 100, 220, 255, 160, 45, 220, 255]);
    assert!(rgba[12] < 110 && rgba[14] < 90);
    assert_eq!(rgba[13], 215);
    assert_eq!(&rgba[16..], &[215, 220, 40, 255, 40, 220, 215, 255]);
}

fn font(size: f32) -> Font {
    static TYPEFACE: OnceLock<Option<Typeface>> = OnceLock::new();
    let typeface =
        TYPEFACE.get_or_init(|| FontMgr::new().match_family_style("Arial", FontStyle::normal()));
    let mut font = typeface
        .as_ref()
        .map(|face| Font::new(face.clone(), size))
        .unwrap_or_else(|| {
            let mut font = Font::default();
            font.set_size(size);
            font
        });
    font.set_scale_x(0.90);
    font
}

/// djay Looper column colours, left to right. They belong to the column, not the loop pack.
const LOOPER_TRACK_COLORS: [(u8, u8, u8); 8] = [
    (30, 130, 230),
    (90, 80, 230),
    (150, 60, 210),
    (220, 80, 170),
    (230, 70, 90),
    (240, 140, 30),
    (235, 200, 40),
    (60, 200, 90),
];
const LOOPER_PAGES: u8 = 3;

/// One side's Looper view: for each of the side's four tracks, a volume bar on the left and
/// the track's six loops on the right (loop 1 at the top, the playing loop solid). A white band
/// behind the columns marks the two rows the pads control on this page.
fn draw_looper(
    canvas: &Canvas,
    side: usize,
    page: u8,
    volumes: &[Option<f32>; 8],
    ghosts: &[Option<f32>; 8],
    playing: &[u8; 8],
    pack: Option<&LooperPack>,
) {
    fill(canvas, 0.0, 0.0, SCREEN_W, SCREEN_H, Color::from_rgb(12, 16, 20));
    let first_loop = 1 + 2 * page;
    text(canvas, "LOOPER", 16.0, 28.0, 20.0, Color::WHITE);
    if let Some(pack) = pack {
        text(canvas, &pack.name, 106.0, 28.0, 16.0, Color::from_rgb(170, 178, 186));
    }
    let info = format!("Page {}/{LOOPER_PAGES} · {first_loop}–{}", page + 1, first_loop + 1);
    let info_font = font(15.0);
    let (info_width, _) = info_font.measure_str(&info, None);
    canvas.draw_str(&info, (SCREEN_W - 16.0 - info_width, 28.0), &info_font, &paint(Color::from_rgb(170, 178, 186)));

    const TOP: f32 = 62.0;
    const BOTTOM: f32 = 240.0;
    const MARGIN: f32 = 12.0;
    const GAP: f32 = 10.0;
    const BAR: f32 = 12.0;
    const BAR_GAP: f32 = 4.0;
    const CELL_GAP: f32 = 3.0;
    let group = (SCREEN_W - 2.0 * MARGIN - 3.0 * GAP) / 4.0;
    let column = group - BAR - BAR_GAP;
    let cell = (BOTTOM - TOP - 5.0 * CELL_GAP) / 6.0;
    let cell_font = font(13.0);
    let label_font = font(14.0);
    // White band behind the two rows the pads control on this page.
    let band_y = TOP + f32::from(2 * page) * (cell + CELL_GAP);
    let band = Rect::from_xywh(4.0, band_y - 2.0, SCREEN_W - 8.0, 2.0 * cell + CELL_GAP + 4.0);
    canvas.draw_round_rect(band, 4.0, 4.0, &paint(Color::from_argb(90, 255, 255, 255)));
    for slot in 0..4 {
        let track = 4 * side + slot;
        let (r, g, b) = LOOPER_TRACK_COLORS[track];
        let color = Color::from_rgb(r, g, b);
        let bar_x = MARGIN + slot as f32 * (group + GAP);
        let x = bar_x + BAR + BAR_GAP;
        // Volume bar to the left of the loops, with its percentage above.
        fill(canvas, bar_x, TOP, BAR, BOTTOM - TOP, Color::from_rgb(28, 34, 40));
        if let Some(volume) = volumes[track] {
            let height = (BOTTOM - TOP) * volume.clamp(0.0, 1.0);
            fill(canvas, bar_x, BOTTOM - height, BAR, height, color);
        }
        // Ghost marker: where the physical fader is while it has not caught the volume.
        if let Some(ghost) = ghosts[track] {
            let y = BOTTOM - (BOTTOM - TOP) * ghost.clamp(0.0, 1.0);
            fill(canvas, bar_x - 3.0, y - 2.0, BAR + 6.0, 4.0, Color::from_argb(200, 255, 255, 255));
            let mut outline = paint(Color::from_argb(160, 255, 255, 255));
            outline.set_style(PaintStyle::Stroke);
            outline.set_stroke_width(1.0);
            canvas.draw_rect(Rect::from_xywh(bar_x - 3.0, y - 2.0, BAR + 6.0, 4.0), &outline);
        }
        let label = volumes[track].map_or_else(|| "—".to_string(), |v| format!("{:.0}%", v * 100.0));
        let (label_width, _) = label_font.measure_str(&label, None);
        canvas.draw_str(&label, (bar_x + (group - label_width) / 2.0, 52.0), &label_font, &paint(Color::WHITE));
        // Six loop cells with the pack's loop names (or the loop number until the pack loads).
        for row in 0..6u8 {
            let y = TOP + f32::from(row) * (cell + CELL_GAP);
            let rect = Rect::from_xywh(x, y + 1.0, column, cell - 2.0);
            let on = playing[track] & (1 << row) != 0;
            if on {
                canvas.draw_round_rect(rect, 3.0, 3.0, &paint(color));
            }
            let mut outline = paint(Color::from_argb(150, r, g, b));
            outline.set_style(PaintStyle::Stroke);
            outline.set_stroke_width(1.0);
            canvas.draw_round_rect(rect, 3.0, 3.0, &outline);
            let cell_label = pack
                .and_then(|pack| pack.loop_name(track, usize::from(row)))
                .map_or_else(|| format!("{}", row + 1), str::to_string);
            let cell_label = fit_text(&cell_font, &cell_label, column - 6.0);
            let (width, bounds) = cell_font.measure_str(&cell_label, None);
            let text_color = if on { Color::from_rgb(12, 16, 20) } else { Color::from_rgb(208, 214, 220) };
            canvas.draw_str(
                &cell_label,
                (x + (column - width) / 2.0, y + cell / 2.0 - bounds.center_y()),
                &cell_font,
                &paint(text_color),
            );
        }
        // Track number under the column, in the track's colour.
        let name = pack
            .and_then(|pack| pack.track_name(track))
            .unwrap_or_else(|| format!("Track {}", track + 1));
        let name = fit_text(&label_font, &name, group);
        let (name_width, _) = label_font.measure_str(&name, None);
        canvas.draw_str(&name, (bar_x + (group - name_width) / 2.0, 262.0), &label_font, &paint(color));
    }
}

/// Looper pack picker over the Looper view: the highlighted pack with its neighbours.
fn draw_pack_picker(canvas: &Canvas, packs: &[PackEntry], selected: usize, current: Option<&LooperPack>) {
    const X: f32 = 40.0;
    const Y: f32 = 46.0;
    const W: f32 = SCREEN_W - 80.0;
    const H: f32 = 190.0;
    let panel = Rect::from_xywh(X, Y, W, H);
    canvas.draw_round_rect(panel, 10.0, 10.0, &paint(Color::from_argb(240, 18, 22, 27)));
    let mut edge = paint(Color::from_rgb(90, 98, 106));
    edge.set_style(PaintStyle::Stroke);
    edge.set_stroke_width(1.5);
    canvas.draw_round_rect(panel, 10.0, 10.0, &edge);
    text(canvas, "LOOPER PACK", X + 16.0, Y + 26.0, 15.0, Color::from_rgb(170, 178, 186));
    let count = format!("{}/{}", selected + 1, packs.len());
    let count_font = font(15.0);
    let (count_width, _) = count_font.measure_str(&count, None);
    canvas.draw_str(&count, (X + W - 16.0 - count_width, Y + 26.0), &count_font, &paint(Color::from_rgb(170, 178, 186)));
    let row_font = font(20.0);
    for offset in -1i32..=1 {
        let index = selected as i32 + offset;
        if index < 0 || index as usize >= packs.len() {
            continue;
        }
        let pack = &packs[index as usize];
        let y = Y + 88.0 + offset as f32 * 40.0;
        if offset == 0 {
            canvas.draw_round_rect(Rect::from_xywh(X + 10.0, y - 26.0, W - 20.0, 36.0), 6.0, 6.0, &paint(Color::from_argb(90, 255, 255, 255)));
        }
        let loaded = current.is_some_and(|current| current.id == pack.id);
        let label = fit_text(&row_font, &format!("{}{}", pack.name, if loaded { "  ✓" } else { "" }), W - 40.0);
        let color = if offset == 0 { Color::WHITE } else { Color::from_rgb(130, 138, 146) };
        canvas.draw_str(&label, (X + 20.0, y), &row_font, &paint(color));
    }
    text(canvas, "Turn Browse to choose · press Browse to load", X + 16.0, Y + H - 14.0, 13.0, Color::from_rgb(170, 178, 186));
}

/// Shortens `value` with an ellipsis until it fits in `width`.
fn fit_text(font: &Font, value: &str, width: f32) -> String {
    if font.measure_str(value, None).0 <= width {
        return value.to_string();
    }
    let mut chars: Vec<char> = value.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate = format!("{}…", chars.iter().collect::<String>().trim_end());
        if font.measure_str(&candidate, None).0 <= width {
            return candidate;
        }
    }
    String::new()
}

fn text(canvas: &Canvas, value: &str, x: f32, y: f32, size: f32, color: Color) {
    canvas.draw_str(value, (x, y), &font(size), &paint(color));
}

fn draw_value_overlay(canvas: &Canvas, label: &str, offset: Option<&str>) {
    let value_font = font(72.0);
    let (width, bounds) = value_font.measure_str(label, None);
    let center_x = SCREEN_W / 2.0;
    let center_y = SCREEN_H / 2.0;
    let value_y = if offset.is_some() {
        center_y - 10.0
    } else {
        center_y
    };
    let offset_font = font(18.0);
    let offset_width = offset.map_or(0.0, |label| offset_font.measure_str(label, None).0);
    let panel_width = width.max(offset_width) + 48.0;
    fill(
        canvas,
        center_x - panel_width / 2.0,
        center_y - 56.0,
        panel_width,
        112.0,
        Color::from_argb(220, 8, 11, 14),
    );
    canvas.draw_str(
        label,
        (center_x - width / 2.0, value_y - bounds.center_y()),
        &value_font,
        &paint(Color::WHITE),
    );
    if let Some(offset) = offset {
        canvas.draw_str(
            offset,
            (center_x - offset_width / 2.0, center_y + 42.0),
            &offset_font,
            &paint(Color::from_rgb(190, 205, 214)),
        );
    }
}

/// On for 400 ms, off for 400 ms.
fn blink_phase() -> bool {
    static START: OnceLock<Instant> = OnceLock::new();
    (START.get_or_init(Instant::now).elapsed().as_millis() / 400) % 2 == 0
}

/// A colour per key around the Camelot wheel (minor keys a little darker).
fn key_color(camelot: &str) -> Option<Color> {
    let (number, minor) = match camelot.strip_suffix('A') {
        Some(number) => (number, true),
        None => (camelot.strip_suffix('B')?, false),
    };
    let number: u8 = number.parse().ok().filter(|n| (1..=12).contains(n))?;
    let hue = f32::from(number - 1) / 12.0 * 360.0;
    let (s, v) = if minor { (0.65, 0.80) } else { (0.50, 0.95) };
    Some(hsv(hue, s, v))
}

fn hsv(h: f32, s: f32, v: f32) -> Color {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to = |v: f32| ((v + m) * 255.0).round() as u8;
    Color::from_rgb(to(r), to(g), to(b))
}

fn is_light(color: Color) -> bool {
    0.299 * f32::from(color.r()) + 0.587 * f32::from(color.g()) + 0.114 * f32::from(color.b()) > 150.0
}

fn open_key(camelot: &str) -> String {
    let Some((number, mode)) = camelot
        .strip_suffix('A')
        .map(|number| (number, 'm'))
        .or_else(|| camelot.strip_suffix('B').map(|number| (number, 'd')))
    else {
        return camelot.to_owned();
    };
    match number.parse::<u8>() {
        Ok(number @ 1..=12) => format!("{}{mode}", (number + 4) % 12 + 1),
        _ => camelot.to_owned(),
    }
}

fn fit_width(value: &str, width: f32, size: f32) -> String {
    let font = font(size);
    if font.measure_str(value, None).0 <= width {
        return value.to_owned();
    }
    let budget = width - font.measure_str("…", None).0;
    let end = value
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|&index| font.measure_str(&value[..index], None).0 <= budget)
        .last()
        .unwrap_or(0);
    format!("{}…", &value[..end])
}

fn cue_color(deck: &DeckUpdate, id: u32) -> Color {
    let rgb = deck.cue_colors.get(&id).copied().unwrap_or_else(|| {
        [
            0xffff5656, 0xff53d9ff, 0xffb77bff, 0xffffbd4a, 0xff67e184, 0xffff72ce, 0xfff5e95b,
            0xff7f9cff,
        ][id as usize % 8]
    });
    Color::from_rgb(
        ((rgb >> 16) & 255) as u8,
        ((rgb >> 8) & 255) as u8,
        (rgb & 255) as u8,
    )
}

/// djay's cue name (its phrase names such as "Intro", "Drop") as a tag to the right of the cue,
/// like djay's phrase labels.
fn draw_cue_name(canvas: &Canvas, x: f32, name: &str, color: Color) {
    if name.trim().is_empty() {
        return;
    }
    // Default names ("Cue 3") show as just their number to keep the waveform clear.
    let name = match name.strip_prefix("Cue ") {
        Some(number) if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) => number,
        _ => name,
    };
    let label_font = font(12.0);
    let label = fit_text(&label_font, name, 110.0);
    let (width, _) = label_font.measure_str(&label, None);
    let left = x + 6.0;
    if left > SCREEN_W || left + width + 8.0 < 0.0 {
        return;
    }
    let tag = Rect::from_xywh(left, DETAIL_TOP + 3.0, width + 8.0, 16.0);
    canvas.draw_round_rect(tag, 3.0, 3.0, &paint(Color::from_argb(200, color.r() / 3, color.g() / 3, color.b() / 3)));
    let mut edge = paint(color);
    edge.set_style(PaintStyle::Stroke);
    edge.set_stroke_width(1.0);
    canvas.draw_round_rect(tag, 3.0, 3.0, &edge);
    canvas.draw_str(&label, (left + 4.0, DETAIL_TOP + 15.0), &label_font, &paint(Color::WHITE));
}

fn triangle(canvas: &Canvas, x: f32, y: f32, color: Color, down: bool) {
    let mut path = PathBuilder::new();
    path.move_to((x, y));
    if down {
        path.line_to((x - 5.0, y - 7.0));
        path.line_to((x + 5.0, y - 7.0));
    } else {
        path.line_to((x - 5.0, y + 7.0));
        path.line_to((x + 5.0, y + 7.0));
    }
    path.close();
    let mut p = paint(color);
    p.set_style(PaintStyle::Fill);
    canvas.draw_path(&path.detach(), &p);
}

fn draw_image(canvas: &Canvas, bytes: &Option<Arc<Vec<u8>>>, x: f32, y: f32, w: f32, h: f32) {
    let Some(bytes) = bytes else { return };
    let Some(image) = Image::from_encoded(Data::new_copy(bytes.as_slice())) else {
        return;
    };
    draw_cover(canvas, &image, Rect::from_xywh(x, y, w, h));
}

fn draw_cover(canvas: &Canvas, image: &Image, rect: Rect) {
    canvas.draw_image_rect(image, None, rect, &paint(Color::WHITE));
}

fn displayed_bpm(deck: &DeckUpdate, performer: &performer::DeckDisplay) -> Option<f64> {
    deck.title.as_ref().and(performer.tempo).map(|(bpm, _)| bpm).or(deck.bpm)
}

fn displayed_bpm_percent(deck: &DeckUpdate, performer: &performer::DeckDisplay) -> Option<f64> {
    deck.title.as_ref().and(performer.tempo).map(|(_, percent)| percent)
        .or_else(|| deck.speed_state.map(|speed| speed * 100.0))
        .filter(|percent| percent.is_finite() && *percent > -100.0)
}

fn deck_header_color(deck: usize) -> Color {
    if deck < 2 { Color::WHITE } else { Color::from_rgb(56, 169, 255) }
}

fn draw_deck(
    canvas: &Canvas,
    index: usize,
    d: &DeckUpdate,
    browser_cover: Option<&Image>,
    performer: &performer::DeckDisplay,
    performer_palette: Option<&[[u8; 3]; 256]>,
    detail_seconds: f64,
    comment: Option<&str>,
    grid: Option<&Grid>,
) {
    let accent = if index % 2 == 0 {
        Color::from_rgb(255, 157, 46)
    } else {
        Color::from_rgb(56, 169, 255)
    };
    fill(
        canvas,
        0.0,
        0.0,
        SCREEN_W,
        SCREEN_H,
        Color::from_rgb(15, 20, 24),
    );
    fill(canvas, 0.0, 0.0, SCREEN_W, 3.0, deck_header_color(index));
    draw_image(canvas, &d.artwork, 0.0, 6.0, 54.0, 54.0);
    if d.artwork.is_none() && let Some(cover) = browser_cover {
        draw_cover(canvas, cover, Rect::from_xywh(0.0, 6.0, 54.0, 54.0));
    }
    let tx = if d.artwork.is_some() || browser_cover.is_some() { 60.0 } else { 2.0 };
    const STATS_LEFT: f32 = 348.0;
    const STATS_RIGHT: f32 = SCREEN_W - 12.0;
    let title = d.title.as_deref().unwrap_or("Waiting for track");
    let artist = d
        .artist
        .as_deref()
        .unwrap_or("SYSTEM ONE telemetry connected");
    let available = STATS_LEFT - tx - 12.0;
    let title_size = 22.0;
    let artist_size = 16.0;
    let comment_size = 14.0;
    text(
        canvas,
        &fit_width(title, available, title_size),
        tx,
        27.0,
        title_size,
        Color::from_rgb(242, 245, 247),
    );
    text(
        canvas,
        &fit_width(artist, available, artist_size),
        tx,
        49.0,
        artist_size,
        Color::from_rgb(155, 168, 177),
    );

    if let Some(comment) = comment {
        text(
            canvas,
            &fit_width(comment, available, comment_size),
            tx,
            69.0,
            comment_size,
            Color::from_rgb(155, 168, 177),
        );
    }

    let track_duration = d.duration.filter(|duration| duration.is_finite() && *duration > 0.0);
    let performer_playhead = if d.waveform_chunks.is_empty() && (d.title.is_some() || performer.playhead_ms.is_some()) {
        performer.playhead_ms.map(|ms| f64::from(ms) / 1000.0)
    } else {
        None
    };
    let elapsed_seconds = performer_playhead.or_else(|| {
        d.position.zip(track_duration).map(|(position, duration)| position * duration)
    });
    let elapsed = elapsed_seconds
        .map(format_time)
        .unwrap_or_else(|| "--:--".into());
    let duration = d
        .duration
        .map(format_time)
        .unwrap_or_else(|| "--:--".into());
    let bpm = displayed_bpm(d, performer)
        .map(|bpm| format!("{bpm:.1}"))
        .unwrap_or_else(|| "—".into());
    let percent = displayed_bpm_percent(d, performer)
        .map(|percent| format!("{percent:+.2}%"))
        .unwrap_or_else(|| "—".into());
    // Last 30 seconds: remaining time in red, blinking, like djay.
    let remaining = elapsed_seconds.zip(track_duration).map(|(e, d)| d - e);
    let ending = remaining.is_some_and(|r| (0.0..=30.0).contains(&r));
    let blink_on = blink_phase();
    let time = match remaining {
        Some(r) if ending => format!("-{}", format_time(r.max(0.0))),
        _ => format!("{elapsed} / {duration}"),
    };
    let key = d.key.as_deref();
    let rows = [
        time,
        key.map(open_key).unwrap_or_else(|| "—".into()),
        bpm,
        percent,
    ];
    // Four rows filling the header down to the overview waveform.
    const STATS_SIZE: f32 = 18.0;
    let stats_font = font(STATS_SIZE);
    for (index, value) in rows.iter().enumerate() {
        let y = 22.0 + index as f32 * 20.5;
        let width = stats_font.measure_str(value, None).0;
        let x = STATS_RIGHT - width;
        let mut color = Color::WHITE;
        match index {
            0 if ending => {
                color = if blink_on { Color::from_rgb(255, 60, 60) } else { Color::from_rgb(110, 30, 30) };
            }
            // Key and BPM in rounded tags; the key tag takes the key's colour.
            1 | 2 if value != "—" => {
                let tag = if index == 1 {
                    key.and_then(key_color).unwrap_or(Color::from_rgb(70, 80, 88))
                } else {
                    Color::from_rgb(52, 60, 68)
                };
                let rect = Rect::from_xywh(x - 7.0, y - 15.0, width + 14.0, 19.0);
                let mut p = paint(tag);
                p.set_anti_alias(true);
                canvas.draw_rrect(RRect::new_rect_xy(rect, 9.5, 9.5), &p);
                if index == 1 && is_light(tag) {
                    color = Color::from_rgb(15, 20, 24);
                }
            }
            _ => {}
        }
        canvas.draw_str(value, (x, y), &stats_font, &paint(color));
    }

    fill(
        canvas,
        0.0,
        OVERVIEW_TOP,
        SCREEN_W,
        OVERVIEW_HEIGHT,
        Color::from_rgb(12, 16, 20),
    );
    if let Some(bytes) = &d.overview_waveform
        && let Some(image) = Image::from_encoded(Data::new_copy(bytes.as_slice()))
    {
        draw_waveform_image(canvas, &image, Rect::from_xywh(0.0, OVERVIEW_TOP, SCREEN_W, OVERVIEW_HEIGHT));
    }
    if d.overview_waveform.is_none() && d.title.is_some() {
        draw_performer_overview(canvas, performer, performer_palette, d.duration, accent);
    }
    if ending && !blink_on {
        // Last 30 seconds: the whole overview blinks.
        fill(canvas, 0.0, OVERVIEW_TOP, SCREEN_W, OVERVIEW_HEIGHT, Color::from_argb(110, 255, 40, 40));
    }
    if let Some(position) = performer_playhead.zip(track_duration)
        .map(|(elapsed, duration)| elapsed / duration).or(d.position)
    {
        let px = position.clamp(0.0, 1.0) as f32 * SCREEN_W;
        // The part already played is darker, like djay.
        fill(canvas, 0.0, OVERVIEW_TOP, px, OVERVIEW_HEIGHT, Color::from_argb(150, 0, 0, 0));
        let mut p = paint(Color::from_rgb(255, 69, 69));
        p.set_stroke_width(2.0);
        canvas.draw_line((px, OVERVIEW_TOP), (px, OVERVIEW_TOP + OVERVIEW_HEIGHT), &p);
    }
    if let Some(duration) = d.duration.filter(|v| *v > 0.0) {
        for (&id, &pos) in &d.cue_positions {
            let x = (cue_seconds(d, pos).unwrap_or(pos) / duration).clamp(0.0, 1.0) as f32 * SCREEN_W;
            triangle(canvas, x.clamp(5.0, SCREEN_W - 5.0), OVERVIEW_TOP + 8.0, cue_color(d, id), true);
        }
        if let Some(seconds) = d.temp_cue_position.and_then(|pos| cue_seconds(d, pos)) {
            let x = (seconds / duration).clamp(0.0, 1.0) as f32 * SCREEN_W;
            triangle(canvas, x.clamp(5.0, SCREEN_W - 5.0), OVERVIEW_TOP + 8.0, Color::WHITE, true);
        }
        // Decks C/D: hot cues from the PERFORMER feed on the overview too.
        for &(ms, argb) in performer.cues.iter().flatten() {
            let x = (f64::from(ms) / 1000.0 / duration).clamp(0.0, 1.0) as f32 * SCREEN_W;
            let color = Color::from_rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8);
            triangle(canvas, x.clamp(5.0, SCREEN_W - 5.0), OVERVIEW_TOP + 8.0, color, true);
        }
    }

    fill(
        canvas,
        0.0,
        DETAIL_TOP,
        SCREEN_W,
        DETAIL_HEIGHT,
        Color::from_rgb(8, 11, 14),
    );
    let performer_detail = d.waveform_chunks.is_empty() && (d.title.is_some() || performer.playhead_ms.is_some());
    let elapsed = if performer_detail {
        let elapsed = elapsed_seconds
            .or_else(|| performer.initial_detail_ms.map(|ms| f64::from(ms) / 1000.0))
            .unwrap_or(0.0);
        draw_performer_detail(canvas, performer, performer_palette, elapsed, detail_seconds, track_duration, accent);
        elapsed
    } else {
        draw_detail(canvas, d, detail_seconds);
        elapsed_seconds.unwrap_or(0.0)
    };
    let detail_x = |seconds: f64| PLAYHEAD_X + ((seconds - elapsed) / detail_seconds) as f32 * SCREEN_W;
    if d.duration.is_some() {
        let has_engaged_region = d.loop_regions.values().any(|&(_, _, status)| status == 2);
        for &(start, end, status) in d.loop_regions.values() {
            if let (Some(start), Some(end)) = (cue_seconds(d, start), cue_seconds(d, end)) {
                // Region status can arrive independently of the auto-loop toggle.
                let active = status == 2
                    || (!has_engaged_region
                        && d.loop_enabled == Some(true)
                        && status == 1
                        && (start..end).contains(&elapsed));
                if !active {
                    continue;
                }
                let x = |seconds| detail_x(seconds).clamp(0.0, SCREEN_W);
                let (left, right) = (x(start), x(end));
                if right > left {
                    fill(
                        canvas,
                        left,
                        DETAIL_TOP,
                        right - left,
                        DETAIL_HEIGHT,
                        Color::from_argb(72, 61, 225, 157),
                    );
                }
            }
        }
    }
    // Decks C/D: the PERFORMER feed reports the engaged loop in milliseconds.
    if performer_detail && let Some((start_ms, end_ms)) = performer.loop_ms {
        let x = |ms: i32| detail_x(f64::from(ms) / 1000.0).clamp(0.0, SCREEN_W);
        let (left, right) = (x(start_ms), x(end_ms));
        if right > left {
            fill(canvas, left, DETAIL_TOP, right - left, DETAIL_HEIGHT, Color::from_argb(72, 61, 225, 157));
        }
    }
    // Decks C/D: beat lines from djay's analysis, styled like the A/B grid (bars in yellow).
    // Prefer the grid djay sends live for the loaded track; fall back to its analysis file.
    let grid = performer.grid.as_deref().or(grid);
    if performer_detail && let Some(grid) = grid {
        let from = (elapsed - detail_seconds * PLAYHEAD_FRACTION) as f32;
        let to = (elapsed + detail_seconds * (1.0 - PLAYHEAD_FRACTION)) as f32;
        let first = grid.beats.partition_point(|&time| time < from);
        for (index, &time) in grid.beats.iter().enumerate().skip(first) {
            if time > to {
                break;
            }
            let x = detail_x(f64::from(time));
            let bar = grid.is_bar(index);
            let mut p = paint(if bar { Color::from_rgb(255, 224, 77) } else { Color::from_argb(110, 69, 255, 255) });
            p.set_stroke_width(if bar { 1.5 } else { 0.75 });
            canvas.draw_line((x, DETAIL_TOP + 1.0), (x, DETAIL_BOTTOM - 1.0), &p);
        }
    }
    let mut playhead = paint(Color::from_rgb(255, 69, 69));
    playhead.set_stroke_width(2.0);
    canvas.draw_line((PLAYHEAD_X, DETAIL_TOP), (PLAYHEAD_X, DETAIL_BOTTOM), &playhead);
    // Decks C/D: hot cues from the PERFORMER feed, drawn like the A/B cue markers.
    if performer_detail {
        for &(ms, argb) in performer.cues.iter().flatten() {
            let x = detail_x(f64::from(ms) / 1000.0);
            if (0.0..=SCREEN_W).contains(&x) {
                let color = Color::from_rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8);
                triangle(canvas, x, DETAIL_TOP + 7.0, color, true);
                triangle(canvas, x, DETAIL_BOTTOM - 7.0, color, false);
            }
        }
    }
    if d.duration.is_some() {
        for (&id, &pos) in &d.cue_positions {
            let seconds = cue_seconds(d, pos).unwrap_or(pos);
            let cx = detail_x(seconds);
            if (0.0..=SCREEN_W).contains(&cx) {
                triangle(canvas, cx, DETAIL_TOP + 7.0, cue_color(d, id), true);
                triangle(canvas, cx, DETAIL_BOTTOM - 7.0, cue_color(d, id), false);
            }
            if let Some(name) = d.cue_names.get(&id) {
                draw_cue_name(canvas, cx, name, cue_color(d, id));
            }
        }
        if let Some(seconds) = d.temp_cue_position.and_then(|pos| cue_seconds(d, pos)) {
            let x = detail_x(seconds);
            if (0.0..=SCREEN_W).contains(&x) {
                triangle(canvas, x, DETAIL_TOP + 7.0, Color::WHITE, true);
            }
        }
    }
}

fn performer_color(palette: Option<&[[u8; 3]; 256]>, index: u8, fallback: Color) -> Color {
    palette.map_or(fallback, |palette| {
        let [r, g, b] = palette[usize::from(index)];
        Color::from_rgb(r, g, b)
    })
}

fn draw_performer_overview(
    canvas: &Canvas,
    deck: &performer::DeckDisplay,
    palette: Option<&[[u8; 3]; 256]>,
    duration: Option<f64>,
    accent: Color,
) {
    // The PERFORMER overview only fills the middle rows of its 16-row image; stretch the used
    // rows to the overview's full height so it reads like decks A/B.
    let used_rows = deck.overview.iter().map(|column| column.height).max().unwrap_or(0);
    if let Some(image) = &deck.overview_image {
        let used = f32::from(used_rows.clamp(4, 16));
        let height = OVERVIEW_HEIGHT * 16.0 / used;
        canvas.save();
        canvas.clip_rect(Rect::from_xywh(0.0, OVERVIEW_TOP, SCREEN_W, OVERVIEW_HEIGHT), None, None);
        draw_waveform_image(
            canvas,
            image,
            Rect::from_xywh(0.0, OVERVIEW_TOP + (OVERVIEW_HEIGHT - height) / 2.0, SCREEN_W, height),
        );
        canvas.restore();
        return;
    }
    let mut partial = [performer::Column::default(); 240];
    let (columns, max_height) = if !deck.overview.is_empty() {
        (deck.overview.as_slice(), 16.0)
    } else if !deck.accumulated_overview.is_empty() {
        (deck.accumulated_overview.as_slice(), 72.0)
    } else if let Some(duration) = duration.filter(|duration| *duration > 0.0) {
        for (&start_ms, tile) in &deck.detail {
            for (i, &column) in tile.columns.iter().enumerate() {
                let ms = f64::from(start_ms)
                    + i as f64 * deck.tile_ms() / performer::DETAIL_WIDTH as f64;
                let x = (ms / (duration * 1000.0) * partial.len() as f64) as usize;
                if let Some(bin) = partial.get_mut(x) && column.height > bin.height {
                    *bin = column;
                }
            }
        }
        (partial.as_slice(), 72.0)
    } else {
        return;
    };
    // Normalise to the tallest column so the overview uses its full height.
    let tallest = columns.iter().map(|column| f32::from(column.height)).fold(0.0, f32::max);
    let max_height = if tallest > 0.0 { tallest.min(max_height) } else { max_height };
    let width = SCREEN_W / columns.len() as f32;
    for (x, column) in columns.iter().enumerate().filter(|(_, column)| column.height != 0) {
        let h = f32::from(column.height) * OVERVIEW_HEIGHT / max_height;
        let color = performer_color(palette, column.color, accent);
        fill_waveform(canvas, x as f32 * width, OVERVIEW_TOP + (OVERVIEW_HEIGHT - h) / 2.0, width, h, color);
    }
}

fn draw_performer_detail(
    canvas: &Canvas,
    deck: &performer::DeckDisplay,
    palette: Option<&[[u8; 3]; 256]>,
    elapsed: f64,
    seconds: f64,
    duration: Option<f64>,
    accent: Color,
) {
    let first_ms = (elapsed - seconds * PLAYHEAD_FRACTION) * 1000.0;
    let width = (deck.tile_ms() / performer::DETAIL_WIDTH as f64 / (seconds * 1000.0) * f64::from(SCREEN_W)) as f32;
    let last_ms = first_ms + seconds * 1000.0;
    canvas.save();
    canvas.clip_rect(Rect::from_xywh(0.0, DETAIL_TOP, SCREEN_W, DETAIL_HEIGHT), None, None);
    // While detail tiles arrive, use the same track's overview in uncovered
    // portions of the window. Leave the area outside the track empty.
    if let Some(track_ms) = duration.map(|seconds| seconds * 1000.0)
        && !deck.overview.is_empty()
    {
        for x in 0..SCREEN_W as u32 {
            let ms = first_ms + (f64::from(x) + 0.5) * (last_ms - first_ms) / f64::from(SCREEN_W);
            if !(0.0..track_ms).contains(&ms)
                || deck.detail.range(..=ms as u32).next_back().is_some_and(|(&start, _)| {
                    ms < f64::from(start) + deck.tile_ms()
                })
            {
                continue;
            }
            let index = (ms / track_ms * deck.overview.len() as f64) as usize;
            if let Some(column) = deck.overview.get(index).filter(|column| column.height != 0) {
                let h = f32::from(column.height) / 16.0 * (DETAIL_HEIGHT - 8.0);
                let color = performer_color(palette, column.color, accent);
                fill_waveform(canvas, x as f32, DETAIL_CENTER - h / 2.0, 1.0, h, color);
            }
        }
    }
    for (&start_ms, tile) in deck.detail.range(
        (first_ms - deck.tile_ms()).max(0.0) as u32..=last_ms as u32,
    ) {
        if let Some(image) = &tile.image {
            let x = ((f64::from(start_ms) - first_ms) / (seconds * 1000.0) * f64::from(SCREEN_W)) as f32;
            draw_waveform_image(canvas, image, Rect::from_xywh(x, DETAIL_TOP + 4.0, width * performer::DETAIL_WIDTH as f32, DETAIL_HEIGHT - 8.0));
            continue;
        }
        for (index, column) in tile.columns.iter().enumerate() {
            if column.height == 0 {
                continue;
            }
            let ms = f64::from(start_ms)
                + index as f64 * deck.tile_ms() / performer::DETAIL_WIDTH as f64;
            let x = ((ms - first_ms) / (seconds * 1000.0) * f64::from(SCREEN_W)) as f32;
            if (0.0..SCREEN_W).contains(&x) {
                let h = f32::from(column.height) / 72.0 * (DETAIL_HEIGHT - 8.0);
                let color = performer_color(palette, column.color, accent);
                fill_waveform(canvas, x, DETAIL_CENTER - h / 2.0, width, h, color);
            }
        }
    }
    canvas.restore();
}

fn draw_detail(canvas: &Canvas, d: &DeckUpdate, seconds: f64) {
    const RATE: f64 = 315.0;
    let elapsed = d
        .position
        .zip(d.duration)
        .map(|(p, len)| p * len)
        .unwrap_or(0.0);
    let center = if elapsed.is_finite() {
        (elapsed.max(0.0) * RATE).min(u32::MAX as f64)
    } else {
        0.0
    };
    let span = seconds * RATE;
    let start = center - span * PLAYHEAD_FRACTION;
    if !start.is_finite() || start + span >= u32::MAX as f64 {
        return;
    }
    // Anchor each envelope bar to track sample coordinates so the waveform does
    // not shift by fractional pixels as the 12 second viewport scrolls.
    let bin_size = (span / f64::from(SCREEN_W)).ceil().max(1.0) as u64;
    let mut offset = if start <= 0.0 {
        0
    } else {
        (start as u64 / bin_size) * bin_size
    };
    let end = (start + span).ceil() as u64;
    while offset < end {
        let mut rgb = [0u64; 3];
        let mut peak = 0u8;
        let mut count = 0u64;
        for sample in offset..offset.saturating_add(bin_size) {
            if let Some((&chunk_offset, bytes)) = d.waveform_chunks.range(..=sample).next_back() {
                let local = sample - chunk_offset;
                if local < (bytes.len() / 4) as u64 {
                    let at = local as usize * 4;
                    for channel in 0..3 {
                        rgb[channel] += u64::from(bytes[at + channel]);
                    }
                    peak = peak.max(bytes[at + 3]);
                    count += 1;
                }
            }
        }
        if count > 0 {
            let color = Color::from_rgb(
                (rgb[0] / count) as u8,
                (rgb[1] / count) as u8,
                (rgb[2] / count) as u8,
            );
            let h = (f32::from(peak) / 255.0 * (DETAIL_HEIGHT - 8.0)).max(1.0);
            let x = (offset as f64 - start) as f32 / span as f32 * SCREEN_W;
            let width = bin_size as f32 / span as f32 * SCREEN_W;
            if x < SCREEN_W && x + width > 0.0 {
                fill_waveform(canvas, x, DETAIL_CENTER - h / 2.0, width, h, color);
            }
        }
        offset += bin_size;
    }
    let Some(rate) = d.sample_rate.filter(|r| *r > 0.0) else {
        return;
    };
    // Captured grids use absolute track samples only when the reported track
    // start is zero. Interpolate beats between received anchors as the GUI does.
    if d.track_start != Some(0.0) {
        return;
    }
    let mut grid_lines = Vec::with_capacity(d.beat_grid.len().saturating_mul(4));
    for anchor in &d.beat_grid {
        grid_lines.push((anchor.sample, anchor.beat));
    }
    for pair in d.beat_grid.windows(2) {
        let first = pair[0];
        let next = pair[1];
        let beat_span = next.beat - first.beat;
        if !next.sample.is_finite() || next.sample <= first.sample || !(2..=16).contains(&beat_span)
        {
            continue;
        }
        for step in 1..beat_span {
            let sample = first.sample
                + (next.sample - first.sample) * f64::from(step) / f64::from(beat_span);
            grid_lines.push((sample, first.beat + step));
        }
    }
    for (anchor_sample, beat) in grid_lines {
        let sample = anchor_sample / rate * RATE;
        let x = ((sample - start) / span) as f32 * SCREEN_W;
        if (0.0..=SCREEN_W).contains(&x) {
            let bar = beat.rem_euclid(4) == 0;
            let mut p = paint(if bar {
                Color::from_rgb(255, 224, 77)
            } else {
                Color::from_argb(110, 69, 255, 255)
            });
            p.set_stroke_width(if bar { 1.5 } else { 0.75 });
            canvas.draw_line((x, DETAIL_TOP + 1.0), (x, DETAIL_BOTTOM - 1.0), &p);
        }
    }
}

fn draw_load_warning(canvas: &Canvas) {
    fill(canvas, 0.0, 0.0, SCREEN_W, SCREEN_H, Color::from_argb(210, 8, 11, 14));
    fill(canvas, 57.0, 82.0, 366.0, 108.0, Color::from_rgb(28, 35, 42));
    text(canvas, "Deck is playing", 76.0, 116.0, 23.0, Color::WHITE);
    text(canvas, "Pause the deck before loading a track.", 76.0, 143.0, 16.0, Color::WHITE);
    text(canvas, "Back to dismiss", 76.0, 171.0, 15.0, Color::from_rgb(255, 187, 96));
}

fn draw_browser_sort(canvas: &Canvas, sort: LibrarySort) {
    fill(canvas, 74.0, 78.0, 332.0, 100.0, Color::from_rgb(22, 30, 36));
    text(canvas, "SORT BY", 92.0, 102.0, 13.0, Color::from_rgb(155, 168, 177));
    text(canvas, sort.label(), 92.0, 136.0, 25.0, Color::WHITE);
    let direction = if sort.ascending { "Ascending" } else { "Descending" };
    text(canvas, direction, 92.0, 162.0, 15.0, Color::from_rgb(155, 168, 177));
}

const FOLDER_BLUE: Color = Color::from_rgb(64, 156, 255);

/// A small folder icon: a tab on the top left and a rounded body.
fn draw_folder(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, color: Color) {
    let mut p = paint(color);
    p.set_anti_alias(true);
    let tab = Rect::from_xywh(x, y, w * 0.45, h * 0.3);
    canvas.draw_rrect(RRect::new_rect_xy(tab, 1.5, 1.5), &p);
    let body = Rect::from_xywh(x, y + h * 0.18, w, h * 0.82);
    canvas.draw_rrect(RRect::new_rect_xy(body, 2.0, 2.0), &p);
}

fn draw_browser(
    canvas: &Canvas,
    deck: usize,
    library: &LibrarySnapshot,
    highlighted_row: Option<u32>,
    artwork: &HashMap<u32, Image>,
    sort: LibrarySort,
) {
    let accent = deck_header_color(deck);
    fill(
        canvas,
        0.0,
        0.0,
        SCREEN_W,
        SCREEN_H,
        Color::from_rgb(12, 16, 20),
    );
    fill(canvas, 0.0, 0.0, SCREEN_W, 3.0, accent);
    // Blue folder before the current list's name, so you can see where you are.
    draw_folder(canvas, 3.0, 7.0, 18.0, 14.0, FOLDER_BLUE);
    text(
        canvas,
        &fit_width(&library.title.to_uppercase(), 354.0, 15.0),
        26.0,
        19.0,
        15.0,
        Color::WHITE,
    );
    let browser_width = font(13.0).measure_str("BROWSER", None).0;
    text(canvas, "BROWSER", SCREEN_W - browser_width - 2.0, 19.0, 13.0, accent);
    fill(canvas, 0.0, 23.0, SCREEN_W, 15.0, Color::from_rgb(20, 27, 32));
    text(
        canvas,
        "TITLE",
        2.0,
        34.0,
        12.0,
        Color::from_rgb(126, 139, 149),
    );
    let show_track_columns = library.rows.iter().any(|row| row.kind == "Track");
    if show_track_columns {
        for (label, x) in [("ARTIST", 240.0), ("BPM", 390.0), ("KEY", 435.0)] {
            text(canvas, label, x, 34.0, 12.0, Color::from_rgb(126, 139, 149));
        }
    }
    let title_right = if show_track_columns { 234.0 } else { SCREEN_W - 2.0 };
    let known_end = library.rows.last().map_or(0, |row| u64::from(row.id) + 1);
    let total = library.row_count.unwrap_or(known_end).max(known_end);
    let visible_count = usize::try_from(total).unwrap_or(usize::MAX);
    let first = highlighted_row
        .map(|id| (id as usize).saturating_sub(3))
        .unwrap_or(0)
        .min(visible_count.saturating_sub(7));
    let end = (first + 7).min(visible_count);
    for (row_index, position) in (first..end).enumerate() {
        let row_id = u32::try_from(position).ok();
        let row = row_id.and_then(|id| library.row(id));
        let y = 40.0 + row_index as f32 * 29.0;
        if row_id == highlighted_row && row_id.is_some() {
            fill(canvas, 0.0, y, SCREEN_W, 29.0, Color::from_rgb(88, 61, 32));
        } else if row_index % 2 == 0 {
            fill(canvas, 0.0, y, SCREEN_W, 29.0, Color::from_rgb(18, 24, 28));
        }
        let Some(row) = row else { continue };
        let title_x = if row.kind == "Track" {
            let cover = Rect::from_xywh(0.0, y + 2.0, 25.0, 25.0);
            if let Some(image) = artwork.get(&row.id) {
                draw_cover(canvas, image, cover);
            } else {
                canvas.draw_rect(cover, &paint(Color::from_rgb(26, 33, 39)));
            }
            30.0
        } else {
            // Folders and playlists get the blue folder too.
            draw_folder(canvas, 4.0, y + 8.0, 17.0, 13.0, FOLDER_BLUE);
            26.0
        };
        text(
            canvas,
            &fit_width(
                if row.title.is_empty() {
                    &row.kind
                } else {
                    &row.title
                },
                title_right - title_x,
                16.0,
            ),
            title_x,
            y + 20.0,
            16.0,
            Color::from_rgb(242, 245, 247),
        );
        if show_track_columns && row.kind == "Track" {
            text(
                canvas,
                &fit_width(&row.artist, 143.0, 14.0),
                240.0,
                y + 20.0,
                14.0,
                Color::from_rgb(155, 168, 177),
            );
            text(
                canvas,
                &row.bpm.map(|v| format!("{v:.0}")).unwrap_or_default(),
                390.0,
                y + 20.0,
                14.0,
                Color::WHITE,
            );
            text(
                canvas,
                &row.key.as_deref().map(open_key).unwrap_or_default(),
                435.0,
                y + 20.0,
                14.0,
                Color::WHITE,
            );
        }
    }
    if library.rows.is_empty() {
        text(
            canvas,
            "WAITING FOR LIBRARY TELEMETRY",
            104.0,
            145.0,
            14.0,
            Color::from_rgb(76, 89, 99),
        );
    }
    fill(canvas, 0.0, 251.0, SCREEN_W, 1.0, Color::from_rgb(39, 50, 59));
    let count = format!("{}–{} OF {}", first + 1, end, total);
    let count_width = font(12.0).measure_str(&count, None).0;
    text(
        canvas,
        &count,
        (SCREEN_W - count_width) / 2.0,
        269.0,
        12.0,
        Color::from_rgb(126, 139, 149),
    );
    let time = highlighted_row
        .and_then(|id| library.row(id))
        .and_then(|row| row.duration)
        .map(format_time);
    let preview = time.map_or_else(|| "PREVIEW".into(), |time| format!("PREVIEW  {time}"));
    if show_track_columns {
        let label = sort.label();
        let width = font(12.0).measure_str(label, None).0;
        let x = 2.0;
        text(canvas, label, x, 269.0, 12.0, accent);
        triangle(
            canvas, x + width + 12.0, if sort.ascending { 260.0 } else { 267.0 },
            accent, !sort.ascending,
        );
    }
    let preview_width = font(12.0).measure_str(&preview, None).0;
    text(canvas, &preview, SCREEN_W - preview_width - 2.0, 269.0, 12.0, accent);
}

fn cue_seconds(deck: &DeckUpdate, position: f64) -> Option<f64> {
    if !position.is_finite() || position < 0.0 {
        return None;
    }
    if let Some(rate) = deck.sample_rate.filter(|r| *r > 0.0) {
        Some(position / rate)
    } else if let (Some(length), Some(duration)) =
        (deck.length_samples.filter(|n| *n > 0), deck.duration)
    {
        Some(position / length as f64 * duration)
    } else {
        None
    }
}

fn format_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "--:--".into();
    }
    let seconds = seconds as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod browser_tests {
    use super::*;

    #[test]
    fn folder_scroll_fetches_an_uncached_row_before_moving() {
        let mut screen = ScreenState::default();
        screen.update_library(LibraryUpdate {
            row_count: Some(92),
            selected: Some(59),
            ..Default::default()
        });
        assert_eq!(screen.advance_playlist_highlight(8), 8);
        assert_eq!(screen.next_folder_scroll(), None);
        assert_eq!(screen.next_uncached_folder_row(), Some(60));

        screen.update_library(LibraryUpdate {
            rows: vec![crate::telemetry::LibraryRow { id: 60, ..Default::default() }],
            ..Default::default()
        });
        assert_eq!(screen.next_folder_scroll(), Some(1));
        assert_eq!(screen.next_folder_scroll(), None);
    }

    #[test]
    fn folder_scroll_batches_in_the_middle_and_single_steps_at_the_edge() {
        let mut screen = ScreenState::default();
        screen.update_library(LibraryUpdate {
            row_count: Some(12),
            selected: Some(2),
            rows: (0..12).map(|id| crate::telemetry::LibraryRow { id, ..Default::default() }).collect(),
            ..Default::default()
        });
        assert_eq!(screen.advance_playlist_highlight(12), 9);
        assert_eq!(screen.next_folder_scroll(), Some(6));
        screen.update_library(LibraryUpdate { selected: Some(5), ..Default::default() });
        assert_eq!(screen.next_folder_scroll(), None);
        screen.update_library(LibraryUpdate { selected: Some(8), ..Default::default() });
        assert_eq!(screen.next_folder_scroll(), Some(1));
    }

    #[test]
    fn folder_scroll_waits_for_confirmation_and_discards_unexpected_moves() {
        let mut screen = ScreenState::default();
        screen.update_library(LibraryUpdate {
            row_count: Some(6),
            selected: Some(1),
            rows: (0..6).map(|id| crate::telemetry::LibraryRow {
                id,
                kind: "Playlist".into(),
                ..Default::default()
            }).collect(),
            ..Default::default()
        });
        assert_eq!(screen.advance_playlist_highlight(4), 4);
        assert_eq!(screen.next_folder_scroll(), Some(1));
        assert_eq!(screen.next_folder_scroll(), None);
        screen.update_library(LibraryUpdate { selected: Some(2), ..Default::default() });
        assert_eq!(screen.next_folder_scroll(), Some(1));
        screen.update_library(LibraryUpdate { selected: Some(0), ..Default::default() });
        assert_eq!(screen.next_folder_scroll(), None);
        assert_eq!(screen.browser_highlight(), Some(0));
    }

    #[test]
    fn browse_stops_before_current_folder_header() {
        let mut screen = ScreenState::default();
        screen.update_library(LibraryUpdate {
            title: Some("Disco".into()),
            row_count: Some(3),
            selected: Some(2),
            rows: vec![crate::telemetry::LibraryRow {
                title: "Disco".into(),
                kind: "Folder".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        assert_eq!(screen.advance_playlist_highlight(-3), 1);
        assert_eq!(screen.browser_highlight(), Some(1));
        assert_eq!(screen.advance_playlist_highlight(-1), 0);
    }

    #[test]
    fn playlist_keeps_early_track_rows_when_title_arrives_last() {
        let mut screen = ScreenState::default();
        screen.library.title = "Folder".into();
        screen.library.row_count = Some(92);
        screen.await_library_navigation(true);
        screen.update_library(LibraryUpdate {
            row_count: Some(3),
            selected: Some(0),
            rows: vec![crate::telemetry::LibraryRow {
                kind: "Track".into(),
                title: "First song".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        screen.update_library(LibraryUpdate {
            title: Some("Playlist".into()),
            ..Default::default()
        });

        assert_eq!(screen.library.row_count, Some(3));
        assert_eq!(screen.library.row(0).unwrap().title, "First song");
        assert!(!screen.library_navigation_pending());
    }

    #[test]
    fn browse_turns_stop_at_folder_edges_before_djay_confirms() {
        let mut screen = ScreenState::default();
        screen.update_library(LibraryUpdate {
            title: Some("Folder".into()),
            row_count: Some(5),
            selected: Some(2),
            ..LibraryUpdate::default()
        });

        assert_eq!(screen.advance_playlist_highlight(8), 2);
        assert_eq!(screen.browser_highlight(), Some(4));
        screen.update_library(LibraryUpdate {
            selected: Some(1),
            ..LibraryUpdate::default()
        });
        assert_eq!(screen.advance_playlist_highlight(1), 0);
        screen.update_library(LibraryUpdate {
            selected: Some(3),
            ..LibraryUpdate::default()
        });
        assert_eq!(screen.advance_playlist_highlight(1), 0);
        assert_eq!(screen.advance_playlist_highlight(-8), 4);
        assert_eq!(screen.advance_playlist_highlight(-1), 0);

        screen.await_library_navigation(false);
        screen.update_library(LibraryUpdate {
            row_count: Some(5),
            selected: Some(2),
            ..LibraryUpdate::default()
        });
        assert_eq!(screen.library.selected, None);
        assert_eq!(screen.advance_playlist_highlight(1), 0);
        screen.update_library(LibraryUpdate {
            title: Some("Parent".into()),
            row_count: Some(10),
            selected: Some(4),
            ..LibraryUpdate::default()
        });
        assert!(screen.library_navigation_pending());
        screen.library_settle_until = Some(Instant::now());
        assert_eq!(screen.advance_playlist_highlight(1), 1);
    }
}
