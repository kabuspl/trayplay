use std::{
    process::Command,
    sync::{Arc, Mutex},
};

use cpp::cpp;
use cstr::cstr;
use futures::executor::block_on;
use qmetaobject::{QmlEngine, qml_register_singleton_instance, qrc, queued_callback};
use qttypes::{QString, QUrl, QVariant};
use tokio::sync::{RwLock, mpsc::Sender, oneshot};

use crate::{
    ActionEvent,
    config::Config,
    ui::{
        messagebox::{MessageBoxHelper, MessageBoxResult},
        settings::Settings,
        tray::TrayHelper,
    },
    utils::is_flatpak,
};

mod messagebox;
mod settings;
mod tray;

cpp! {{
    #include <QTranslator>
    #include <QQmlEngine>
    #include <QCoreApplication>
    #include <QtGui/QGuiApplication>
    #include <QtGui/QIcon>
    #include <QQuickStyle>
    #include <QQmlContext>
    #include <QQmlApplicationEngine>
    #include <KLocalizedQmlContext>
    #include <KLocalizedString>
    #include <KAboutData>
}}

pub enum UiMessage {
    ShowWindow(String),
    ShowInfo {
        title: String,
        text: String,
        reply: oneshot::Sender<MessageBoxResult>,
    },
    ShowError {
        title: String,
        text: String,
        reply: oneshot::Sender<MessageBoxResult>,
    },
}

pub struct Ui {
    tx: std::sync::mpsc::Sender<UiMessage>,
    wake: Arc<dyn Fn(()) + Send + Sync>,
}

impl Ui {
    pub async fn new(ui_ready_rx: oneshot::Receiver<Ui>) -> Self {
        ui_ready_rx.await.expect("Qt init failed")
    }

    pub fn show_window(&self, id: &str) {
        let _ = self.tx.send(UiMessage::ShowWindow(id.to_string()));
        (self.wake)(());
    }

    pub async fn show_info(&self, title: &str, text: &str) -> MessageBoxResult {
        let (reply_tx, reply_rx) = oneshot::channel();
        let _ = self.tx.send(UiMessage::ShowInfo {
            title: title.into(),
            text: text.into(),
            reply: reply_tx,
        });
        (self.wake)(());
        reply_rx.await.unwrap()
    }

    pub async fn show_error(&self, title: &str, text: &str) -> MessageBoxResult {
        let (reply_tx, reply_rx) = oneshot::channel();
        let _ = self.tx.send(UiMessage::ShowError {
            title: title.into(),
            text: text.into(),
            reply: reply_tx,
        });
        (self.wake)(());
        reply_rx.await.unwrap()
    }
}

pub fn run_qt_ui(
    action_event_tx: Sender<ActionEvent>,
    config: Arc<RwLock<Config>>,
    cmd_tx: std::sync::mpsc::Sender<UiMessage>,
    cmd_rx: std::sync::mpsc::Receiver<UiMessage>,
    ui_ready_tx: oneshot::Sender<Ui>,
) {
    let mut engine = QmlEngine::new();

    settings_ui();

    {
        let engine_ptr = engine.cpp_ptr();

        let version = QString::from(env!("CARGO_PKG_VERSION"));
        let gsr_version = QString::from(
            String::from_utf8_lossy(
                &Command::new("gpu-screen-recorder")
                    .arg("--version")
                    .output()
                    .unwrap()
                    .stdout,
            )
            .to_string()
            .replace('\n', ""),
        );

        cpp!(unsafe [engine_ptr as "QQmlEngine *", version as "QString", gsr_version as "QString"] {
            KLocalizedString::setApplicationDomain("trayplay");

            QGuiApplication::setDesktopFileName(QStringLiteral("ovh.kabus.TrayPlay"));
            QGuiApplication::setWindowIcon(QIcon::fromTheme("ovh.kabus.TrayPlay"));
            QQuickStyle::setStyle(QStringLiteral("org.kde.desktop"));

            auto ctx = new KLocalizedQmlContext(engine_ptr);
            engine_ptr->rootContext()->setContextObject(ctx);
            QQmlEngine::setContextForObject(ctx, engine_ptr->rootContext());

            KAboutData aboutData(QStringLiteral("TrayPlay"), QStringLiteral("TrayPlay"),
                version, i18n("Instant replay recorder"), KAboutLicense::GPL_V3,
                i18n("© 2026 Jakub Sakra"), QStringLiteral(), QStringLiteral("https://github.com/kabuspl/trayplay"),
                QStringLiteral("https://github.com/kabuspl/trayplay/issues"));
            aboutData.setDesktopFileName("ovh.kabus.TrayPlay");
            aboutData.addAuthor(QStringLiteral("Jakub Sakra"), i18n("Creator"),
                QStringLiteral("me@kabus.ovh"), QStringLiteral("https://kabus.ovh"));
            aboutData.addComponent(QStringLiteral("gpu-screen-recorder"), i18n("Recording backend"),
                gsr_version, QStringLiteral("https://git.dec05eba.com/gpu-screen-recorder/about/"),
                KAboutLicense::GPL_V3);

            KAboutData::setApplicationData(aboutData);
        });
    }

    let settings = block_on(Settings::new(config.clone(), action_event_tx.clone()));
    qml_register_singleton_instance(cstr!("Settings"), 1, 0, cstr!("Settings"), settings);

    let pending_reply: messagebox::PendingReply = Arc::new(Mutex::new(None));
    let message_box_helper = MessageBoxHelper::new(pending_reply.clone());
    qml_register_singleton_instance(
        cstr!("MessageBoxHelper"),
        1,
        0,
        cstr!("MessageBoxHelper"),
        message_box_helper,
    );

    let tray_helper = block_on(TrayHelper::new(config.clone(), action_event_tx.clone()));
    qml_register_singleton_instance(cstr!("TrayHelper"), 1, 0, cstr!("TrayHelper"), tray_helper);

    engine.set_property(QString::from("isFlatpak"), QVariant::from(is_flatpak()));

    engine.load_url(QUrl::from_user_input("qrc:/ui/main.qml".into()));

    let engine_ptr = engine.cpp_ptr();
    let wake: Arc<dyn Fn(()) + Send + Sync> = Arc::new(queued_callback(move |()| {
        while let Ok(msg) = cmd_rx.try_recv() {
            match msg {
                UiMessage::ShowWindow(id) => {
                    cpp!(unsafe [engine_ptr as "QQmlEngine *", id as "QString"] {
                        QObject* root_object = ((QQmlApplicationEngine*)engine_ptr)->rootObjects().first();
                        if (!root_object) { return; }
                        QObject* window = root_object->findChild<QObject*>(id);
                        if (!window) { return; }
                        window->setProperty("visible", QVariant::fromValue(true));
                    });
                }
                UiMessage::ShowInfo { title, text, reply } => {
                    *pending_reply.lock().unwrap() = Some(reply);
                    let icon = QVariant::from(QString::from("dialog-information"));
                    let title = QVariant::from(QString::from(title));
                    let text = QVariant::from(QString::from(text));
                    cpp!(unsafe [engine_ptr as "QQmlEngine *", icon as "QVariant", title as "QVariant", text as "QVariant"] {
                        QObject* root_object = ((QQmlApplicationEngine*)engine_ptr)->rootObjects().first();
                        QObject* messageBox = root_object->findChild<QObject*>("messageBox");
                        messageBox->setProperty("icon", icon);
                        messageBox->setProperty("title", title);
                        messageBox->setProperty("text", text);
                        messageBox->setProperty("visible", true);
                    });
                }
                UiMessage::ShowError { title, text, reply } => {
                    *pending_reply.lock().unwrap() = Some(reply);
                    let icon = QVariant::from(QString::from("dialog-error"));
                    let title = QVariant::from(QString::from(title));
                    let text = QVariant::from(QString::from(text));
                    cpp!(unsafe [engine_ptr as "QQmlEngine *", icon as "QVariant", title as "QVariant", text as "QVariant"] {
                        QObject* root_object = ((QQmlApplicationEngine*)engine_ptr)->rootObjects().first();
                        QObject* messageBox = root_object->findChild<QObject*>("messageBox");
                        messageBox->setProperty("icon", icon);
                        messageBox->setProperty("title", title);
                        messageBox->setProperty("text", text);
                        messageBox->setProperty("visible", true);
                    });
                }
            }
        }
    }));

    let _ = ui_ready_tx.send(Ui { tx: cmd_tx, wake });

    engine.exec();
}

qrc!(settings_ui, "ui" as "ui" {
    "main.qml",
    "AudioPage.qml",
    "AboutPage.qml",
    "VideoPage.qml",
    "MainPage.qml",
    "MessageBox.qml",
    "SettingsWindow.qml",
    "components/ConfigLabel.qml",
    "components/ConfigRadio.qml",
    "components/ConfigCategoryDelegate.qml",
});
