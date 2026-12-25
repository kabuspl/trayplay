#![recursion_limit = "256"]

use std::{error::Error, str::FromStr, sync::Arc, time::Duration};

use ashpd::{AppID, register_host_app};
use config::Config;
use futures::executor::block_on;
use gsr::GpuScreenRecorder;
use kwin::KWinScriptManager;
use log::{error, info, warn};
use logger::{CombinedLogger, UiLogger};
use tokio::sync::{RwLock, mpsc, oneshot};
use tokio::time::sleep;
use utils::ask_path;
use zbus::{Connection, names::BusName, proxy};

use crate::{
    ui::{Ui, run_qt_ui},
    utils::is_kde,
};

mod active_window;
mod config;
mod gsr;
mod kwin;
mod logger;
mod shortcuts;
mod ui;
mod utils;

#[derive(Debug)]
pub enum ActionEvent {
    SaveReplay,
    Quit,
    Unknown,
    ChangeReplayPath,
    ConfigSaved,
    ToggleReplay,
    ShowWindow(String),
    ShowInfo(String, String),
    ShowError(String, String),
    GsrCrashed,
}

#[proxy(
    interface = "org.kde.osdService",
    default_service = "org.kde.plasmashell",
    default_path = "/org/kde/osdService"
)]
trait OsdService {
    #[zbus(name = "showText")]
    fn show_text(&self, icon: &str, text: &str) -> zbus::Result<()>;
}

fn main() -> Result<(), Box<dyn Error>> {
    let (action_tx, action_rx) = mpsc::channel(8);

    let env_logger = env_logger::builder()
        .parse_env(env_logger::Env::default().default_filter_or("warn"))
        .build();

    let kdialog_logger = UiLogger {
        action_event_tx: action_tx.clone(),
    };

    log::set_max_level(env_logger.filter());
    log::set_boxed_logger(Box::new(CombinedLogger(vec![
        Box::new(env_logger),
        Box::new(kdialog_logger),
    ])))?;

    let config = Arc::new(RwLock::new(block_on(Config::load(action_tx.clone()))));

    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (ui_ready_tx, ui_ready_rx) = oneshot::channel();

    let backend = run_backend(action_rx, action_tx.clone(), config.clone(), ui_ready_rx);

    run_qt_ui(action_tx, config, cmd_tx, cmd_rx, ui_ready_tx);

    backend.join().unwrap();
    Ok(())
}

fn run_backend(
    mut action_rx: mpsc::Receiver<ActionEvent>,
    action_tx: mpsc::Sender<ActionEvent>,
    config: Arc<RwLock<Config>>,
    ui_ready_rx: oneshot::Receiver<Ui>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let ui = Ui::new(ui_ready_rx).await;

            let connection = Connection::session().await.unwrap();
            let service_name = "ovh.kabus.TrayPlay";
            let proxy = zbus::fdo::DBusProxy::new(&connection).await.unwrap();
            let exists = proxy
                .name_has_owner(BusName::try_from(service_name).unwrap())
                .await
                .unwrap();

            if exists {
                error!("Cannot start more than one instance of TrayPlay!");
                ui.show_error(
                    "TrayPlay",
                    "Cannot start more than one instance of TrayPlay!",
                )
                .await;
                std::process::exit(1);
            }

            let kwin_script_manager = KWinScriptManager::new().await.unwrap();
            if is_kde() {
                kwin_script_manager.load().await;
            }

            register_host_app(AppID::from_str("ovh.kabus.TrayPlay").unwrap())
                .await
                .unwrap();

            shortcuts::setup_global_shortcuts(action_tx.clone());

            let app_name = Arc::new(RwLock::new("unknown".to_string()));
            active_window::setup_active_window_manager(app_name.clone(), config.clone())
                .await
                .unwrap();

            let mut gpu_screen_recorder =
                GpuScreenRecorder::new(config.clone(), app_name.clone(), action_tx.clone())
                    .await
                    .unwrap();
            if config.read().await.recording_enabled {
                handle_gsr_start_result(gpu_screen_recorder.start().await);
            }

            let conn = Connection::session().await.unwrap();
            let osd_service = OsdServiceProxy::new(&conn).await.unwrap();

            loop {
                if let Some(action) = action_rx.recv().await {
                    match action {
                        ActionEvent::SaveReplay => {
                            info!("Saving replay from {}", app_name.read().await);
                            match gpu_screen_recorder.save_replay().await {
                                Ok(_) => {
                                    if is_kde() {
                                        let text = format!(
                                            "Replay from \"{}\" saved!",
                                            app_name.read().await
                                        );
                                        let _ = osd_service.show_text("media-record", &text).await;
                                    }
                                }
                                Err(err) => match err {
                                    gsr::Error::RecorderNotRunning => {
                                        error!(
                                            "Replay recording is either turned off or has crashed."
                                        )
                                    }
                                    err => {
                                        error!("Failed to save replay: {}", err);
                                    }
                                },
                            }
                        }
                        ActionEvent::Quit => {
                            if is_kde() {
                                kwin_script_manager.unload().await;
                            }
                            if let Err(err) = gpu_screen_recorder.stop().await {
                                error!("Failed to stop recorder: {}", err);
                            }
                            std::process::exit(0);
                        }
                        ActionEvent::ChangeReplayPath => {
                            let mut config = config.write().await;
                            match ask_path(true, &config.replay_directory).await {
                                Ok(directory) => {
                                    if let Some(directory) = directory {
                                        config.replay_directory = directory;
                                        config.save().await;
                                    }
                                }
                                Err(err) => {
                                    error!("Error when asking for replay directory: {}", err);
                                }
                            };
                        }
                        ActionEvent::ConfigSaved => {
                            if gpu_screen_recorder.is_running() {
                                if let Err(err) = gpu_screen_recorder.stop().await {
                                    error!("Failed to stop recorder: {}", err);
                                }
                                handle_gsr_start_result(gpu_screen_recorder.start().await);
                            }
                        }
                        ActionEvent::ToggleReplay => {
                            if gpu_screen_recorder.is_running() {
                                if let Err(err) = gpu_screen_recorder.stop().await {
                                    error!("Failed to stop recorder: {}", err);
                                }
                                if is_kde() {
                                    let _ = osd_service
                                        .show_text(
                                            "media-playback-stopped",
                                            "Replay recording stopped",
                                        )
                                        .await;
                                }
                                let mut config = config.write().await;
                                config.recording_enabled = false;
                                config.save().await;
                            } else {
                                if let Err(err) = gpu_screen_recorder.start().await {
                                    error!("Failed to start recorder: {}", err);
                                }
                                if is_kde() {
                                    let _ = osd_service
                                        .show_text(
                                            "media-playback-playing",
                                            "Replay recording started",
                                        )
                                        .await;
                                }
                                let mut config = config.write().await;
                                config.recording_enabled = true;
                                config.save().await;
                            }
                        }
                        ActionEvent::ShowWindow(id) => {
                            ui.show_window(&id);
                        }
                        ActionEvent::ShowInfo(title, text) => {
                            let _ = ui.show_info(&title, &text).await;
                        }
                        ActionEvent::ShowError(title, text) => {
                            let _ = ui.show_error(&title, &text).await;
                        }
                        ActionEvent::GsrCrashed => {
                            sleep(Duration::from_secs(2)).await;
                            handle_gsr_start_result(gpu_screen_recorder.start().await);
                            if is_kde() {
                                let _ = osd_service
                                    .show_text(
                                        "dialog-warning",
                                        "Replay recording restarted after a crash",
                                    )
                                    .await;
                            }
                        }
                        other => {
                            warn!("Unhandled action event: {:?}", other)
                        }
                    }
                }
            }
        });
    })
}

fn handle_gsr_start_result(result: Result<(), gsr::Error>) {
    match result {
        Ok(gsr) => gsr,
        Err(err) => match err {
            gsr::Error::IoError(err) => match err.kind() {
                std::io::ErrorKind::NotFound => error!("gpu-screen-recorder is not installed!"),
                err => error!("Error while starting gpu-screen-recorder: {}", err),
            },
            err => error!("Error while starting gpu-screen-recorder: {}", err),
        },
    }
}
