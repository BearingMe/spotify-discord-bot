use std::{sync::mpsc as std_mpsc, thread, time::Duration};

use anyhow::{Context as _, Result};
use eframe::egui;
use tokio::sync::{mpsc, watch};

use crate::{
    adapters::spotify,
    application::{
        self,
        config::{self, ConfigError, Settings},
        status::{AppStatus, StatusReporter},
    },
    modules::storage::Storage,
};

enum UiCommand {
    Start,
    Stop,
}

struct RunningBot {
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

enum ControllerEvent {
    Command(Option<UiCommand>),
    Finished(Option<anyhow::Result<()>>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Dashboard,
    Settings,
}

pub struct BotApp {
    page: Page,
    commands: mpsc::UnboundedSender<UiCommand>,
    status: watch::Receiver<AppStatus>,
    storage: Storage,
    settings: Settings,
    discord_token_input: String,
    discord_token_configured: bool,
    spotify_paired: bool,
    settings_feedback: Option<String>,
}

impl BotApp {
    /// Create the app from the controller channels, storage and loaded settings.
    fn new(
        commands: mpsc::UnboundedSender<UiCommand>,
        status: watch::Receiver<AppStatus>,
        storage: Storage,
        settings: Settings,
        discord_token_configured: bool,
        spotify_paired: bool,
        settings_feedback: Option<String>,
    ) -> Self {
        Self {
            page: Page::Dashboard,
            commands,
            status,
            storage,
            settings,
            discord_token_input: String::new(),
            discord_token_configured,
            spotify_paired,
            settings_feedback,
        }
    }

    /// Send a command to the bot controller, ignoring a closed channel.
    fn send(&self, command: UiCommand) {
        let _ = self.commands.send(command);
    }

    /// Draw a titled card showing a colored status value.
    fn status_card(ui: &mut egui::Ui, title: &str, value: &str, color: egui::Color32) {
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.label(egui::RichText::new(title).small().weak());
                ui.add_space(4.0);
                ui.label(egui::RichText::new(value).strong().color(color));
            });
    }

    /// Save edited settings and the token input, then report the result.
    fn save_settings(&mut self) {
        if let Err(error) = self.settings.save(&self.storage) {
            self.settings_feedback = Some(format!(
                "Could not save settings: {}",
                format_config_error(error)
            ));
            return;
        }
        if !self.discord_token_input.trim().is_empty() {
            if let Err(error) =
                Settings::save_discord_token(&self.storage, &self.discord_token_input)
            {
                self.settings_feedback = Some(format!(
                    "Settings saved, but Discord token could not be saved: {}",
                    format_config_error(error)
                ));
                return;
            }
            self.discord_token_input.clear();
            self.discord_token_configured = true;
        }
        self.settings_feedback = Some("Settings saved. Restart the bot to apply changes.".into());
    }

    /// Delete the saved Discord token and report the result.
    fn forget_discord_token(&mut self) {
        match Settings::delete_discord_token(&self.storage) {
            Ok(()) => {
                self.discord_token_configured = false;
                self.settings_feedback = Some("Saved Discord token removed.".into());
            }
            Err(error) => {
                self.settings_feedback = Some(format!(
                    "Could not remove Discord token: {}",
                    format_config_error(error)
                ));
            }
        }
    }

    /// Delete the saved Spotify credentials and report the result.
    fn forget_spotify_pairing(&mut self) {
        match spotify::forget_saved_credentials(&self.storage) {
            Ok(()) => {
                self.spotify_paired = false;
                self.settings_feedback = Some(
                    "Saved Spotify pairing removed. Pair again in Spotify after restarting the bot."
                        .into(),
                );
            }
            Err(error) => {
                self.settings_feedback =
                    Some(format!("Could not remove Spotify pairing: {error:#}"));
            }
        }
    }

    /// Re-check whether Spotify credentials are saved and report the result.
    fn refresh_spotify_pairing(&mut self) {
        match spotify::has_saved_credentials(&self.storage) {
            Ok(paired) => {
                self.spotify_paired = paired;
                self.settings_feedback = Some("Spotify pairing status refreshed.".into());
            }
            Err(error) => {
                self.settings_feedback =
                    Some(format!("Could not read Spotify pairing status: {error:#}"));
            }
        }
    }
}

impl BotApp {
    /// Draw the status cards, start/stop controls and recent activity.
    fn dashboard_page(&mut self, ui: &mut egui::Ui, status: &AppStatus) {
        ui.label("Spotify Connect audio routed to your Discord voice channel.");
        ui.add_space(12.0);

        ui.columns(2, |columns| {
            Self::status_card(
                &mut columns[0],
                "DISCORD",
                &status.discord,
                state_color(&status.discord),
            );
            Self::status_card(
                &mut columns[1],
                "AUDIO PROVIDER",
                &status.provider,
                state_color(&status.provider),
            );
        });
        ui.add_space(8.0);
        Self::status_card(
            ui,
            "VOICE CHANNEL",
            &status.voice,
            if status.voice == "Not connected" {
                egui::Color32::GRAY
            } else {
                GREEN
            },
        );

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            let can_start = matches!(status.phase.as_str(), "Stopped" | "Error");
            let can_stop = matches!(status.phase.as_str(), "Starting" | "Running");
            if ui
                .add_enabled(can_start, egui::Button::new("Start bot"))
                .clicked()
            {
                self.send(UiCommand::Start);
            }
            if ui
                .add_enabled(can_stop, egui::Button::new("Stop bot"))
                .clicked()
            {
                self.send(UiCommand::Stop);
            }
        });

        if let Some(error) = &status.error {
            ui.add_space(8.0);
            ui.colored_label(RED, error);
        }

        ui.add_space(14.0);
        ui.label(egui::RichText::new("Recent activity").strong());
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .max_height(140.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if status.activity.is_empty() {
                        ui.label(egui::RichText::new("No activity yet.").weak());
                    } else {
                        for item in &status.activity {
                            ui.label(item);
                        }
                    }
                });
        });

        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(
                "Choose playlists and control playback in the Spotify app. Use /join and /leave in Discord.",
            )
            .small()
            .weak(),
        );
    }

    /// Draw the settings form, grouped into Discord, Spotify and Logging sections.
    fn settings_page(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Changes apply the next time the bot starts.").weak());
        ui.add_space(8.0);

        section(ui, "Discord", |ui| {
            field_grid(ui, "discord_grid", |ui| {
                ui.label("Bot token");
                ui.add(
                    egui::TextEdit::singleline(&mut self.discord_token_input)
                        .password(true)
                        .desired_width(f32::INFINITY)
                        .hint_text(if self.discord_token_configured {
                            "Saved (leave blank to keep)"
                        } else {
                            "Paste your bot token"
                        }),
                );
                ui.end_row();

                ui.label("Allowed user IDs");
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings.control_user_ids)
                        .desired_width(f32::INFINITY)
                        .hint_text("Comma-separated"),
                );
                ui.end_row();

                ui.label("Server ID");
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings.guild_scope)
                        .desired_width(f32::INFINITY)
                        .hint_text("Optional; blank registers commands globally"),
                );
                ui.end_row();
            });
            if self.discord_token_configured && ui.small_button("Forget saved token").clicked() {
                self.forget_discord_token();
            }
        });

        section(ui, "Spotify", |ui| {
            field_grid(ui, "spotify_grid", |ui| {
                ui.label("Device name");
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings.spotify_device_name)
                        .desired_width(f32::INFINITY)
                        .char_limit(config::MAX_SPOTIFY_DEVICE_NAME_CHARS),
                );
                ui.end_row();

                ui.label("Pairing");
                ui.horizontal(|ui| {
                    if self.spotify_paired {
                        ui.colored_label(GREEN, "Paired");
                    } else {
                        ui.label(egui::RichText::new("Not paired").weak());
                    }
                    if ui.small_button("Refresh").clicked() {
                        self.refresh_spotify_pairing();
                    }
                    if self.spotify_paired && ui.small_button("Forget").clicked() {
                        self.forget_spotify_pairing();
                    }
                });
                ui.end_row();
            });
        });

        section(ui, "Logging", |ui| {
            field_grid(ui, "logging_grid", |ui| {
                ui.label("Log level");
                egui::ComboBox::from_id_salt("log_level")
                    .selected_text(self.settings.log_level.as_str())
                    .show_ui(ui, |ui| {
                        for level in config::LogLevel::ALL {
                            ui.selectable_value(
                                &mut self.settings.log_level,
                                level,
                                level.as_str(),
                            );
                        }
                    });
                ui.end_row();
            });
            ui.label(
                egui::RichText::new("Applies after restarting the app.")
                    .small()
                    .weak(),
            );
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Save settings").clicked() {
                self.save_settings();
            }
            if let Some(message) = &self.settings_feedback {
                ui.label(message);
            }
        });
    }
}

impl eframe::App for BotApp {
    /// Draw one frame: header with page tabs and status, then the selected page.
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(250));
        let status = self.status.borrow_and_update().clone();

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("Voice Room Bot");
                ui.add_space(12.0);
                ui.selectable_value(&mut self.page, Page::Dashboard, "Dashboard");
                ui.selectable_value(&mut self.page, Page::Settings, "Settings");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (label, color) = match status.phase.as_str() {
                        "Running" => ("RUNNING", GREEN),
                        "Starting" | "Stopping" => ("WORKING", AMBER),
                        "Error" => ("ERROR", RED),
                        _ => ("STOPPED", egui::Color32::GRAY),
                    };
                    ui.label(egui::RichText::new(label).strong().color(color));
                });
            });
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(6.0);
                match self.page {
                    Page::Dashboard => self.dashboard_page(ui, &status),
                    Page::Settings => self.settings_page(ui),
                }
            });
        });
    }
}

const GREEN: egui::Color32 = egui::Color32::from_rgb(92, 196, 132);
const AMBER: egui::Color32 = egui::Color32::from_rgb(235, 184, 82);
const RED: egui::Color32 = egui::Color32::from_rgb(235, 100, 100);

/// Draw a titled, framed settings section.
fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.label(egui::RichText::new(title).strong());
    ui.add_space(2.0);
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    ui.add_space(10.0);
}

/// Lay out label/field rows in two aligned columns.
fn field_grid(ui: &mut egui::Ui, id: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([12.0, 8.0])
        .min_col_width(110.0)
        .show(ui, body);
}

/// Pick a display color for a connection status value.
fn state_color(value: &str) -> egui::Color32 {
    if value == "Connected" {
        GREEN
    } else if value == "Connecting" || value == "Reconnecting" || value == "Starting" {
        AMBER
    } else {
        egui::Color32::GRAY
    }
}

/// Format a config error with its full cause chain.
fn format_config_error(error: ConfigError) -> String {
    format!("{:#}", anyhow::Error::new(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::storage::StorageError;

    #[test]
    fn config_feedback_includes_the_underlying_storage_cause() {
        let source = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        let error = ConfigError::Storage(StorageError::ParseSettings(source));

        assert!(
            format_config_error(error).starts_with("could not parse saved settings: EOF"),
            "cause chain should include the JSON error"
        );
    }
}

/// Start the bot controller thread and open the settings window.
pub fn launch() -> Result<()> {
    let storage = Storage::open()?;
    let settings = Settings::load(&storage);
    let (discord_token_configured, discord_status_error) =
        match Settings::has_discord_token(&storage) {
            Ok(configured) => (configured, None),
            Err(error) => (
                false,
                Some(format!(
                    "Could not read Discord token status: {}",
                    format_config_error(error)
                )),
            ),
        };
    let (spotify_paired, spotify_status_error) = match spotify::has_saved_credentials(&storage) {
        Ok(paired) => (paired, None),
        Err(error) => (
            false,
            Some(format!("Could not read Spotify pairing status: {error:#}")),
        ),
    };
    let settings_feedback = discord_status_error.or(spotify_status_error);
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (status_tx, status_rx) = watch::channel(AppStatus::default());
    let (thread_result_tx, thread_result_rx) = std_mpsc::channel();
    let controller_storage = storage.clone();

    let controller_thread = thread::Builder::new()
        .name("bot-runtime".to_owned())
        .spawn(move || {
            let result = (|| -> Result<()> {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .context("could not start the Tokio runtime")?;
                runtime.block_on(run_controller(command_rx, status_tx, controller_storage));
                Ok(())
            })();
            let _ = thread_result_tx.send(result);
        })
        .context("could not start the bot controller thread")?;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([480.0, 520.0])
            .with_min_inner_size([420.0, 440.0]),
        ..Default::default()
    };
    let ui_result = eframe::run_native(
        "Voice Room Bot",
        options,
        Box::new(move |_creation_context| {
            Ok(Box::new(BotApp::new(
                command_tx,
                status_rx,
                storage,
                settings,
                discord_token_configured,
                spotify_paired,
                settings_feedback,
            )))
        }),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()));

    // Keep the backend alive only while the window is open, and allow its
    // asynchronous Discord/Spotify shutdown path to finish before exiting.
    // The sender was moved into the app factory, so closing drops that sender;
    // the controller treats a closed command channel as a shutdown request.
    controller_thread
        .join()
        .map_err(|_| anyhow::anyhow!("bot controller thread panicked"))?;
    let thread_result = thread_result_rx
        .recv()
        .context("bot controller exited without reporting its result")?;
    ui_result?;
    thread_result
}

/// Handle start and stop commands and track the running bot until shutdown.
async fn run_controller(
    mut commands: mpsc::UnboundedReceiver<UiCommand>,
    status_sender: watch::Sender<AppStatus>,
    storage: Storage,
) {
    let reporter = StatusReporter::new(status_sender);
    let (completion_sender, mut completion_receiver) = mpsc::unbounded_channel();
    let mut running: Option<RunningBot> = None;

    loop {
        let event = tokio::select! {
            command = commands.recv() => ControllerEvent::Command(command),
            completion = completion_receiver.recv(), if running.is_some() => {
                ControllerEvent::Finished(completion)
            },
        };

        match event {
            ControllerEvent::Command(Some(UiCommand::Start)) if running.is_none() => {
                reporter.set_phase("Starting");
                reporter.set_error(None);
                reporter.event("Starting bot");
                let (shutdown, shutdown_receiver) = watch::channel(false);
                let reporter = reporter.clone();
                let completion_sender = completion_sender.clone();
                let app_storage = storage.clone();
                let task = tokio::spawn(async move {
                    let bot_task =
                        tokio::spawn(application::run(app_storage, shutdown_receiver, reporter));
                    let result = match bot_task.await {
                        Ok(result) => result,
                        Err(error) => Err(anyhow::Error::new(error).context("bot task failed")),
                    };
                    let _ = completion_sender.send(result);
                });
                running = Some(RunningBot { shutdown, task });
            }
            ControllerEvent::Command(Some(UiCommand::Stop)) => {
                if let Some(bot) = &running {
                    reporter.set_phase("Stopping");
                    reporter.event("Stopping bot");
                    bot.shutdown.send_replace(true);
                }
            }
            ControllerEvent::Command(None) => {
                if let Some(bot) = running.take() {
                    reporter.set_phase("Stopping");
                    bot.shutdown.send_replace(true);
                    let _ = bot.task.await;
                }
                break;
            }
            ControllerEvent::Finished(Some(result)) => {
                if let Some(bot) = running.take() {
                    let _ = bot.task.await;
                }
                match result {
                    Ok(()) => {
                        reporter.set_phase("Stopped");
                        reporter.set_error(None);
                    }
                    Err(error) => {
                        tracing::error!(
                            error = %format!("{error:#}"),
                            "Bot stopped with an error"
                        );
                        reporter.set_phase("Error");
                        reporter.set_error(Some(format!("{error:#}")));
                        reporter.event(format!("Bot stopped: {error:#}"));
                    }
                }
            }
            ControllerEvent::Finished(None) => {
                reporter.set_phase("Error");
                reporter.set_error(Some("Bot task ended unexpectedly".to_owned()));
                running = None;
            }
            ControllerEvent::Command(Some(UiCommand::Start)) => {}
        }
    }
}
