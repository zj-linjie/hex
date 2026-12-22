//! Labs › Backup microphone's own row: which microphone records a dictation
//! when the saved one is connected but silent.

use super::super::controls::{self, Paint};
use super::super::settings::toggle_menu;
use super::super::{Menu, Ui};
use crate::desktop::i18n::{tr, tr_fill};
use rune::{El, row, text};

const MENU: Menu = Menu::Pick("backup-microphone");
const KEY: &str = "backup-microphone-device";

/// The backup's menu: System default first, then every connected input but
/// the saved microphone. A chosen backup that isn't connected stays listed.
pub(super) fn body(ui: &Ui, p: Paint, layer: &mut Vec<El>) -> El {
    let choices = choices(ui);
    let saved = &ui.settings.labs.backup_microphone_device;
    let trigger = controls::value_button(
        p,
        KEY,
        tr("Backup microphone"),
        saved.as_deref().unwrap_or(tr("System default")),
        p.k.glyph.chevron_down,
        |ui| toggle_menu(ui, MENU),
    );
    let mut menu = rune_kit::Menu::new("backup-microphone-menu")
        .trigger(trigger)
        .placement(rune_kit::Placement::BottomEnd)
        .gutter(4.0)
        .min_width(controls::DEVICE_SELECT_WIDTH)
        .open(ui.open == Some(MENU))
        .on_close(|ui: &mut Ui| ui.open = None);
    for (device, label) in choices {
        let item = rune_kit::MenuItem::new(label).checked(&device == saved);
        menu = menu.item(item.on_select(move |ui: &mut Ui| {
            ui.open = None;
            ui.update(|settings| settings.labs.backup_microphone_device = device.clone());
        }));
    }
    let control = menu.build(p.k, layer);
    row()
        .key("backup-microphone-row")
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            text(tr("Backup"))
                .key("label")
                .font(controls::DESCRIPTION)
                .color(p.muted()),
        )
        .child(control)
}

/// Each choice's saved value (`None` is System default) and label.
fn choices(ui: &Ui) -> Vec<(Option<String>, String)> {
    let listed = ui
        .microphones
        .as_ref()
        .ok()
        .map(|devices| devices.names.as_slice())
        .unwrap_or_default();
    let main = ui.settings.microphone.as_deref();
    let mut choices = vec![(None, tr("System default").to_owned())];
    choices.extend(
        listed
            .iter()
            .filter(|name| Some(name.as_str()) != main)
            .map(|name| (Some(name.clone()), name.clone())),
    );
    if let Some(saved) = &ui.settings.labs.backup_microphone_device
        && !choices
            .iter()
            .any(|(device, _)| device.as_ref() == Some(saved))
    {
        // Only a list that names inputs can tell it's missing.
        let label = if listed.is_empty() || Some(saved.as_str()) == main {
            saved.clone()
        } else {
            tr_fill("{} (not connected)", saved)
        };
        choices.push((Some(saved.clone()), label));
    }
    choices
}
