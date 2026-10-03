use std::{sync::mpsc as std_mpsc, thread, time::Duration};

use anyhow::{Context as _, Result};
use eframe::egui;
use tokio::sync::{mpsc, watch};

use crate::{
    bot::{self, BotStatus, StatusReporter},
    config::Config,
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

pub struct BotApp {
    commands: mpsc::UnboundedSender<UiCommand>,
    status: watch::Receiver<BotStatus>,
}

impl BotApp {
    fn new(commands: mpsc::UnboundedSender<UiCommand>, status: watch::Receiver<BotStatus>) -> Self {
        Self { commands, status }
    }

    fn send(&self, command: UiCommand) {
        let _ = self.commands.send(command);
    }

    fn status_card(ui: &mut egui::Ui, title: &str, value: &str, color: egui::Color32) {
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.label(egui::RichText::new(title).small().weak());
                ui.add_space(4.0);
                ui.label(egui::RichText::new(value).strong().color(color));
            });
    }
}

impl eframe::App for BotApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(250));
        let status = self.status.borrow_and_update().clone();

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Voice Room Bot");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (label, color) = match status.phase.as_str() {
                        "Running" => ("RUNNING", egui::Color32::from_rgb(92, 196, 132)),
                        "Starting" | "Stopping" => {
                            ("WORKING", egui::Color32::from_rgb(235, 184, 82))
                        }
                        "Error" => ("ERROR", egui::Color32::from_rgb(235, 100, 100)),
                        _ => ("STOPPED", egui::Color32::GRAY),
                    };
                    ui.label(egui::RichText::new(label).strong().color(color));
                });
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(4.0);
            ui.label("Spotify Connect audio routed to your Discord voice channel.");
            ui.add_space(14.0);

            ui.columns(2, |columns| {
                Self::status_card(
                    &mut columns[0],
                    "DISCORD",
                    &status.discord,
                    state_color(&status.discord),
                );
                Self::status_card(
                    &mut columns[1],
                    "SPOTIFY CONNECT",
                    &status.spotify,
                    state_color(&status.spotify),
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
                    egui::Color32::from_rgb(92, 196, 132)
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
                ui.label(egui::RichText::new(&status.phase).weak());
            });

            if let Some(error) = &status.error {
                ui.add_space(8.0);
                ui.colored_label(egui::Color32::from_rgb(235, 100, 100), error);
            }

            ui.add_space(10.0);
            egui::CollapsingHeader::new("Setup")
                .show(ui, |ui| {
                    ui.label("Settings are read from .env. Secrets are never shown here.");
                    ui.add_space(4.0);
                    ui.label(format!(
                        "Discord token: {}",
                        if std::env::var_os("DISCORD_TOKEN").is_some() {
                            "configured"
                        } else {
                            "missing"
                        }
                    ));
                    ui.label(format!(
                        "Guild scope: {}",
                        std::env::var("DISCORD_GUILD_ID")
                            .ok()
                            .filter(|value| !value.trim().is_empty())
                            .unwrap_or_else(|| "global commands".to_owned())
                    ));
                    let controller_count = std::env::var("BOT_CONTROL_USER_IDS")
                        .map(|value| value.split(',').filter(|id| !id.trim().is_empty()).count())
                        .unwrap_or_default();
                    ui.label(format!("Authorized Discord users: {controller_count}"));
                    ui.label(format!(
                        "Spotify receiver: {}",
                        std::env::var("SPOTIFY_DEVICE_NAME")
                            .unwrap_or_else(|_| "Discord Music Receiver".to_owned())
                    ));
                });

            ui.add_space(6.0);
            ui.label(egui::RichText::new("Recent activity").strong());
            egui::Frame::group(ui.style()).show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(92.0)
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

            ui.add_space(6.0);
            ui.label(egui::RichText::new(
                "Choose playlists and control playback in the Spotify app. Use /join and /leave in Discord.",
            ).small().weak());
        });
    }
}

fn state_color(value: &str) -> egui::Color32 {
    if value == "Connected" {
        egui::Color32::from_rgb(92, 196, 132)
    } else if value == "Connecting" || value == "Reconnecting" || value == "Starting" {
        egui::Color32::from_rgb(235, 184, 82)
    } else {
        egui::Color32::GRAY
    }
}

pub fn launch() -> Result<()> {
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (status_tx, status_rx) = watch::channel(BotStatus::default());
    let (thread_result_tx, thread_result_rx) = std_mpsc::channel();

    let controller_thread = thread::Builder::new()
        .name("bot-runtime".to_owned())
        .spawn(move || {
            let result = (|| -> Result<()> {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .context("could not start the Tokio runtime")?;
                runtime.block_on(run_controller(command_rx, status_tx));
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
        Box::new(move |_creation_context| Ok(Box::new(BotApp::new(command_tx, status_rx)))),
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

async fn run_controller(
    mut commands: mpsc::UnboundedReceiver<UiCommand>,
    status_sender: watch::Sender<BotStatus>,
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
                let config = match Config::load() {
                    Ok(config) => config,
                    Err(error) => {
                        reporter.set_phase("Error");
                        reporter.set_error(Some(format!("{error:#}")));
                        reporter.event(format!("Configuration error: {error}"));
                        continue;
                    }
                };

                let (shutdown, shutdown_receiver) = watch::channel(false);
                let reporter = reporter.clone();
                let completion_sender = completion_sender.clone();
                let task = tokio::spawn(async move {
                    let bot_task = tokio::spawn(bot::run(config, shutdown_receiver, reporter));
                    let result = match bot_task.await {
                        Ok(result) => result,
                        Err(error) => Err(anyhow::anyhow!("bot task failed: {error}")),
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
                        reporter.set_phase("Error");
                        reporter.set_error(Some(format!("{error:#}")));
                        reporter.event(format!("Bot stopped: {error}"));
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
