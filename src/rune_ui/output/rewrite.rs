//! Output's default rewrite destination. The direct service also serves Hotfix.
use super::{
    Button, ButtonVariant, DESCRIPTION, El, Paint, PushSize, TextEdit, TextInput, Ui, col, text, tr,
};
use crate::rune_ui::{controls::segmented, models, modes::Selection};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Route {
    Off,
    OpenCode,
    Go,
    Direct,
}

const ROUTES: [Route; 4] = [Route::Off, Route::OpenCode, Route::Go, Route::Direct];

fn selected(ui: &Ui) -> Route {
    let config = &ui
        .settings
        .dictation_processing
        .default_mode
        .post_processing;
    if config.compatible.selected {
        if ui.settings.labs.opencode_go {
            Route::Go
        } else {
            Route::Direct
        }
    } else if config.enabled {
        Route::OpenCode
    } else {
        Route::Off
    }
}

fn select(ui: &mut Ui, route: Route) {
    if selected(ui) == route {
        return;
    }
    models::close(ui);
    ui.update(|settings| {
        let config = &mut settings.dictation_processing.default_mode.post_processing;
        config.compatible.selected = matches!(route, Route::Go | Route::Direct);
        // Preserve the ordinary OpenCode preference behind the compatible lab.
        if config.compatible.selected {
            settings.labs.opencode_go = route == Route::Go;
        } else {
            config.enabled = route == Route::OpenCode;
        }
    });
}

pub(super) fn panel(ui: &Ui, p: Paint, layer: &mut Vec<El>) -> El {
    let config = &ui
        .settings
        .dictation_processing
        .default_mode
        .post_processing
        .compatible;
    let rewrite = ui.settings.labs.compatible_rewrite;
    let mut panel = col().key("compatible-settings").gap(8.0).child(
        text(if rewrite {
            tr("Text rewrite")
        } else {
            tr("Compatible model")
        })
        .font(p.k.ty.ui)
        .color(p.text()),
    );
    if rewrite {
        let route = selected(ui);
        let direct = super::direct_label(&config.base_url);
        panel = panel.child(segmented(
            p,
            "compatible-choices",
            &[tr("Off"), "OpenCode", tr("OpenCode Go"), direct],
            route as usize,
            |ui, index| select(ui, ROUTES[index]),
        ));
        if ui.settings.labs.hotfix {
            panel = panel.child(
                text(tr(
                    "Go and direct API selections also change the hotword analysis service.",
                ))
                .font(DESCRIPTION)
                .color(p.muted()),
            );
        }
        if route != Route::Off {
            panel = panel.child(
            text(tr(
                "A cloud service receives your transcript. Local addresses stay on this computer.",
            ))
            .font(DESCRIPTION)
            .color(p.muted()),
        );
        }
        match route {
            Route::OpenCode => {
                return panel.children(models::rows(
                    ui,
                    p,
                    models::Target::Mode(Selection::Default),
                    layer,
                ));
            }
            Route::Go => {
                return panel.child(
                    text(tr("OpenCode Go · DeepSeek V4.1 Flash Fast"))
                        .font(p.k.ty.ui)
                        .color(p.text()),
                );
            }
            Route::Direct => (),
            Route::Off => return panel,
        }
    }
    if !config.model.is_empty() {
        panel = panel.child(
            text(config.model.clone())
                .font(p.k.ty.ui)
                .color(p.text())
                .truncate(),
        );
    }
    if !ui.output.compatible_editing {
        panel = panel.child(
            Button::new(tr("Configure model"))
                .variant(ButtonVariant::Ghost)
                .on_press(|ui: &mut Ui| {
                    let config = &ui
                        .settings
                        .dictation_processing
                        .default_mode
                        .post_processing
                        .compatible;
                    ui.output.compatible_url = TextEdit::new(config.base_url.clone());
                    ui.output.compatible_model = TextEdit::new(config.model.clone());
                    ui.output.compatible_credential = TextEdit::new(config.credential_path.clone());
                    ui.output.compatible_editing = true;
                })
                .build_push(p.k)
                .key("compatible-configure"),
        );
    } else {
        panel = panel
            .child(
                Button::new(tr("Use DeepSeek preset"))
                    .variant(ButtonVariant::Ghost)
                    .on_press(|ui: &mut Ui| {
                        ui.output.compatible_url = TextEdit::new("https://api.deepseek.com/v1");
                        ui.output.compatible_model = TextEdit::new("deepseek-flash");
                    })
                    .build_push(p.k)
                    .key("compatible-deepseek"),
            )
            .child(
                TextInput::new(&ui.output.compatible_url)
                    .label(tr("API base URL"))
                    .placeholder("https://api.deepseek.com/v1")
                    .width(None)
                    .on_edit(|ui: &mut Ui| &mut ui.output.compatible_url)
                    .build(p.k)
                    .key("compatible-url"),
            )
            .child(
                TextInput::new(&ui.output.compatible_model)
                    .label(tr("Model ID"))
                    .placeholder("deepseek-flash")
                    .width(None)
                    .on_edit(|ui: &mut Ui| &mut ui.output.compatible_model)
                    .build(p.k)
                    .key("compatible-model"),
            )
            .child(
                TextInput::new(&ui.output.compatible_credential)
                    .label(tr("Credential JSON file path (optional)"))
                    .width(None)
                    .on_edit(|ui: &mut Ui| &mut ui.output.compatible_credential)
                    .build(p.k)
                    .key("compatible-credential"),
            )
            .child(
                Button::new(tr("Check connection and list models"))
                    .variant(ButtonVariant::Ghost)
                    .on_press(|ui: &mut Ui| {
                        if ui.output.compatible_check.is_some() {
                            return;
                        }
                        let url = ui.output.compatible_url.text.trim().to_owned();
                        let path = ui.output.compatible_credential.text.trim().to_owned();
                        ui.output.compatible_checked_source = Some((url.clone(), path.clone()));
                        ui.output.compatible_models.clear();
                        let (sender, receiver) = std::sync::mpsc::channel();
                        let waker = ui.modes.waker.clone();
                        ui.output.compatible_status = Some(tr("Checking…").into());
                        ui.output.compatible_check = Some(receiver);
                        std::thread::spawn(move || {
                            let result = crate::dictation::compatible_api::models(&url, &path)
                                .map_err(|error| error.to_string());
                            let _ = sender.send(result);
                            if let Some(waker) = waker {
                                waker();
                            }
                        });
                    })
                    .build_push(p.k)
                    .key("compatible-check"),
            )
            .child(
                Button::new(tr("Save model"))
                    .variant(ButtonVariant::Ghost)
                    .on_press(|ui: &mut Ui| {
                        let url = ui.output.compatible_url.text.trim().to_owned();
                        let model = ui.output.compatible_model.text.trim().to_owned();
                        let path = ui.output.compatible_credential.text.trim().to_owned();
                        if ui.update(|settings| {
                            let config = &mut settings
                                .dictation_processing
                                .default_mode
                                .post_processing
                                .compatible;
                            config.base_url = url;
                            config.model = model;
                            config.credential_path = path;
                        }) {
                            ui.output.compatible_editing = false;
                        }
                    })
                    .build_push(p.k)
                    .key("compatible-save"),
            );
        if let Some(status) = &ui.output.compatible_status {
            panel = panel.child(text(status).font(DESCRIPTION).color(p.muted()));
        }
        let same_source =
            ui.output
                .compatible_checked_source
                .as_ref()
                .is_some_and(|(url, path)| {
                    url == ui.output.compatible_url.text.trim()
                        && path == ui.output.compatible_credential.text.trim()
                });
        for (index, model) in ui
            .output
            .compatible_models
            .iter()
            .filter(|_| same_source)
            .enumerate()
        {
            let choice = model.clone();
            panel = panel.child(
                Button::new(model)
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |ui: &mut Ui| {
                        ui.output.compatible_model = TextEdit::new(choice.clone());
                    })
                    .build_push(p.k)
                    .key(format!("compatible-model-choice-{index}")),
            );
        }
    }
    panel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_active_provider_shows_its_controls() {
        use rune::accesskit::Action;
        let mut rt = crate::rune_ui::accessibility_tests::runtime("output-go");
        assert_eq!(selected(&rt.state), Route::Go);
        assert!(rt.find("compatible-configure").is_none());
        for (index, route) in [
            (3, Route::Direct),
            (2, Route::Go),
            (1, Route::OpenCode),
            (0, Route::Off),
        ] {
            let (x, y) = rt
                .find(&format!("compatible-choices/segment{index}"))
                .unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            assert_eq!(selected(&rt.state), route);
            if route == Route::Direct {
                assert!(rt.accessibility_action("compatible-configure", Action::Click, None));
                rt.frame(0.0);
            }
            assert_eq!(rt.find("compatible-url").is_some(), route == Route::Direct);
            assert_eq!(
                rt.find("opencode-model").is_some(),
                route == Route::OpenCode
            );
        }
    }

    #[test]
    fn switching_rewrite_routes_preserves_both_models_and_shared_service() {
        let mut ui = Ui::fixture_base();
        ui.pane = crate::rune_ui::Pane::Output;
        ui.settings.labs.compatible_rewrite = true;
        ui.settings.labs.opencode_go = true;
        let config = &mut ui
            .settings
            .dictation_processing
            .default_mode
            .post_processing;
        config.enabled = true;
        config.model = Some("provider/example".into());
        config.variant = Some("high".into());
        config.compatible.selected = true;
        config.compatible.base_url = "https://api.deepseek.com/v1".into();
        config.compatible.model = "deepseek-flash".into();
        config.compatible.credential_path = "fixture.json".into();
        let original = config.clone();
        assert_eq!(selected(&ui), Route::Go);
        for (route, go) in [
            (Route::Off, true),
            (Route::OpenCode, true),
            (Route::Direct, false),
            (Route::OpenCode, false),
            (Route::Go, true),
        ] {
            select(&mut ui, route);
            assert_eq!(selected(&ui), route);
            assert_eq!(ui.settings.labs.opencode_go, go);
            assert_eq!(super::super::needs_models(&ui), route == Route::OpenCode);
        }
        assert_eq!(
            ui.settings
                .dictation_processing
                .default_mode
                .post_processing,
            original
        );
    }
}
