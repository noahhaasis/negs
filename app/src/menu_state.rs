//! What the in-window menu bar shows for each item as it opens: enabled,
//! ticked, and the titles that follow the model ("Undo Change Film", "Done
//! Cropping", "Move 3 Photographs to Recycle Bin…"), as `windows/`'s
//! `update_menu` and `library::update_menu` set them. GPUI 0.2.2's own menus
//! (the Mac's menu bar) can't carry these; ours can.

use gpui::{Action, App, Window};
use negs_app::model::Pane;
use negs_library::{Flag, Order, Version};

use crate::*;

/// An item's state; `title` replaces the menu's own words when set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub enabled: bool,
    pub checked: bool,
    pub title: Option<String>,
}

fn on(enabled: bool) -> Option<State> {
    Some(State { enabled, ..State::default() })
}

fn tick(enabled: bool, checked: bool) -> Option<State> {
    Some(State { enabled, checked, title: None })
}

/// The state the model gives `action`, or None for "enabled if some view
/// handles it" (GPUI's `is_action_available`).
pub fn state(app: &NegsApp, action: &dyn Action, window: &Window, cx: &App) -> Option<State> {
    let model = &app.model;
    let any = action.as_any();
    let photo = model.source.is_some();
    let cropping = model.cropping();
    let library = model.shelf.library.as_ref();
    let can = model.can_change_library();
    let rating_targets = model.rating_targets();
    let has_rating = can && !rating_targets.is_empty();
    let has_edit = can && !model.edit_targets().is_empty();
    let summary = library.zip(rating_targets.first().cloned()).map(|(l, i)| l.summary(&i));
    let rating = summary.as_ref().map(|s| s.rating as i64);
    let flag = summary.as_ref().and_then(|s| s.flag);
    let windows = cfg!(target_os = "windows");
    macro_rules! is {
        ($t:ty) => {
            any.is::<$t>()
        };
    }
    if is!(UndoAction) {
        // A rename or move in the Library is undone once nothing else is left to.
        let moved = crate::library_view::undo_title(app).filter(|_| model.undo_title().is_none());
        let title = moved.map(|t| format!("&{t}")).unwrap_or_else(|| model.undo_title().map_or_else(|| "&Undo".to_string(), |t| format!("&Undo {t}")));
        return Some(State { enabled: (model.undo_title().is_some() || moved.is_some()) && !cropping, checked: false, title: Some(title) });
    }
    if is!(RedoAction) {
        let title = model.redo_title().map_or_else(|| "&Redo".to_string(), |t| format!("&Redo {t}"));
        return Some(State { enabled: model.redo_title().is_some() && !cropping, checked: false, title: Some(title) });
    }
    if is!(EditCut) || is!(EditCopy) || is!(EditPaste) || is!(EditDelete) || is!(EditSelectAll) {
        let editing_text = window.context_stack().iter().any(|c| c.contains("TextInput"));
        if is!(EditSelectAll) {
            return on(editing_text || app.selecting());
        }
        // Outside a field, Copy and Paste are the edits'.
        if is!(EditCopy) {
            return on(editing_text || model.can_copy_edits());
        }
        if is!(EditPaste) {
            return on(editing_text || model.can_paste_edits() || crate::presets::PresetsState::pastes_link(app, cx));
        }
        return on(editing_text);
    }
    if is!(DeselectAll) {
        return on(app.selecting());
    }
    if is!(SavePreview) {
        return on(model.can_save());
    }
    if is!(ExportPhoto) {
        return Some(State { enabled: model.can_export_any(), checked: false, title: Some(format!("&{}", model.export_title())) });
    }
    if is!(ExportContactSheet) {
        return on(model.can_export_sheet());
    }
    if is!(ExportLut) {
        return on(model.can_export_lut());
    }
    if is!(OpenInLightroom) {
        return on(model.can_open_in_lightroom(negs_app::lightroom::Kind::Cloud));
    }
    if is!(OpenInLightroomClassic) {
        return on(model.can_open_in_lightroom(negs_app::lightroom::Kind::Classic));
    }
    if is!(NewPreset) || is!(ImportPresets) || is!(PastePresetLink) {
        return on(model.can_change_presets());
    }
    if is!(CheckForUpdates) {
        return on(crate::updates::configured());
    }
    if is!(ToggleOriginal) {
        return tick(model.can_show_original() && !cropping, model.holding_original);
    }
    if is!(ToggleSample) {
        return tick(
            photo && !cropping && !model.render_failed && model.comparison().is_none() && !app.grid.covers(),
            app.sampler.active,
        );
    }
    for (stars, hit) in [is!(Rate0), is!(Rate1), is!(Rate2), is!(Rate3), is!(Rate4), is!(Rate5)].into_iter().enumerate() {
        if hit {
            return tick(has_rating, rating == Some(stars as i64));
        }
    }
    if is!(FlagPick) {
        return tick(has_rating, flag == Some(Flag::Pick));
    }
    if is!(FlagReject) {
        return tick(has_rating, flag == Some(Flag::Reject));
    }
    if is!(FlagUnflag) {
        return tick(has_rating, summary.is_some() && flag.is_none());
    }
    for (hit, version) in [(is!(KeepRaw), Version::Raw), (is!(KeepJpeg), Version::Jpeg), (is!(KeepBoth), Version::Both)] {
        if hit {
            let kept = model.chosen_version();
            return tick(can && kept.is_some(), kept == Some(Some(version)));
        }
    }
    if is!(ToggleVersion) {
        return on(can && model.chosen_version().is_some());
    }
    if is!(RaiseRating) || is!(LowerRating) {
        return on(has_rating);
    }
    if is!(CopyEdits) || is!(CopyEditsChoosing) {
        return on(model.can_copy_edits());
    }
    if is!(DuplicatePhoto) {
        return on(has_edit);
    }
    if is!(ResetEdits) {
        return on(if library.is_some() { has_edit } else { model.has_catalog() && !cropping });
    }
    if is!(PasteEdits) {
        return on(model.can_paste_edits());
    }
    if is!(PastePrevious) {
        return on(model.can_paste_from_previous());
    }
    if is!(TrashPhoto) {
        let count = model.delete_targets().len();
        let bin = if windows { "Recycle Bin" } else { "Trash" };
        let title = if count > 1 { format!("Move {count} Photographs to {bin}…") } else { format!("&Move to {bin}…") };
        return Some(State { enabled: can && count > 0, checked: false, title: Some(title) });
    }
    if is!(TrashRejected) {
        return on(can && !model.rejected().is_empty());
    }
    if is!(ToggleAdvance) {
        return tick(library.is_some(), model.prefs.library.advance_after_rating);
    }
    if is!(ClearFilter) {
        return on(model.library_filter().active());
    }
    for (order, hit) in [
        (Order::Folder, is!(OrderByFolder)),
        (Order::Name, is!(OrderByName)),
        (Order::NameReversed, is!(OrderByNameReversed)),
        (Order::OldestFirst, is!(OrderOldestFirst)),
        (Order::NewestFirst, is!(OrderNewestFirst)),
        (Order::HighestRated, is!(OrderHighestRated)),
        (Order::LowestRated, is!(OrderLowestRated)),
    ] {
        if hit {
            // A folder's photographs are all in one.
            let possible = order != Order::Folder || model.browsing_imports();
            return tick(library.is_some() && possible, model.library_order() == order);
        }
    }
    if is!(ToggleFolders) {
        return tick(app.grid.covers(), crate::library_view::side(app) == Some(crate::library_view::Side::Folders));
    }
    if is!(ToggleFilmstrip) {
        return tick(true, model.prefs.filmstrip_visible);
    }
    if is!(ShowAdjustments) {
        return tick(true, model.inspector_visible && model.pane() == Pane::Adjustments);
    }
    if is!(ShowPresets) {
        return tick(true, model.inspector_visible && model.pane() == Pane::Presets);
    }
    if is!(ShowRetouch) {
        return tick(model.can_heal(), model.inspector_visible && model.pane() == Pane::Retouch);
    }
    if is!(ToggleInspector) {
        return tick(true, model.inspector_visible);
    }
    if is!(ToggleAllControls) {
        return tick(true, model.prefs.lab_all_controls);
    }
    if is!(ToggleImageOnly) {
        return tick(photo && !cropping, app.canvas.image_only);
    }
    if is!(ToggleFullScreen) {
        return tick(true, window.is_fullscreen());
    }
    if is!(ToggleGrid) {
        return tick(library.is_some() && !cropping, app.grid.shown);
    }
    if is!(ToggleCompare) {
        let title = negs_app::compare::menu_title(model.comparison().is_some()).split('\t').next().unwrap_or_default().to_string();
        return Some(State { enabled: model.can_toggle_compare(), checked: false, title: Some(title) });
    }
    if is!(ToggleSplit) {
        return tick(photo && !cropping, app.canvas.split_mode);
    }
    if is!(ZoomIn) || is!(ZoomOut) {
        return on(app.grid.covers() || (photo && !cropping));
    }
    if is!(ToggleZoomFit) && app.grid.covers() {
        return on(app.library_view.loupe.shown);
    }
    if is!(ZoomFit) || is!(ZoomActual) || is!(ToggleZoomFit) {
        return on(photo && !cropping);
    }
    if is!(FindPhotos) {
        return on(crate::library_view::can_find(app));
    }
    if (is!(RotatePhoto) || is!(RotateCounterclockwise)) && app.grid.covers() {
        return on(has_rating);
    }
    if is!(RotatePhoto) || is!(RotateCounterclockwise) || is!(FlipPhoto) {
        return on(model.image.is_some() && !model.browsing());
    }
    if is!(ToggleCrop) {
        let title = if cropping { "Done &Cropping" } else { "&Crop" };
        return Some(State { enabled: cropping || model.image.is_some(), checked: false, title: Some(title.into()) });
    }
    let guide = guides::Guide::from_key(&model.prefs.guides);
    for (g, hit) in [
        (guides::Guide::None, is!(GuideNone)),
        (guides::Guide::Thirds, is!(GuideThirds)),
        (guides::Guide::Golden, is!(GuideGolden)),
        (guides::Guide::Centre, is!(GuideCentre)),
        (guides::Guide::Diagonals, is!(GuideDiagonals)),
        (guides::Guide::Squares, is!(GuideSquares)),
    ] {
        if hit {
            return tick(true, guide == g);
        }
    }
    let theme = app.theme.name;
    for (name, hit) in [
        (ThemeName::Darkroom, is!(ThemeDarkroom)),
        (ThemeName::ContactSheet, is!(ThemeContactSheet)),
        (ThemeName::LightTable, is!(ThemeLightTable)),
        (ThemeName::Daylight, is!(ThemeDaylight)),
        (ThemeName::Plain, is!(ThemePlain)),
        (ThemeName::PlainDark, is!(ThemePlainDark)),
    ] {
        if hit {
            return tick(true, theme == name);
        }
    }
    let chosen = sheet::from_prefs(&model.prefs);
    for (s, hit) in [
        (sheet::ViewerSheet::Theme, is!(SheetTheme)),
        (sheet::ViewerSheet::Darkroom, is!(SheetDarkroom)),
        (sheet::ViewerSheet::Black, is!(SheetBlack)),
        (sheet::ViewerSheet::Charcoal, is!(SheetCharcoal)),
        (sheet::ViewerSheet::Grey22, is!(SheetGrey22)),
        (sheet::ViewerSheet::MiddleGrey, is!(SheetMiddleGrey)),
        (sheet::ViewerSheet::LightGrey, is!(SheetLightGrey)),
        (sheet::ViewerSheet::Paper, is!(SheetPaper)),
    ] {
        if hit {
            return tick(true, chosen == s);
        }
    }
    None
}
