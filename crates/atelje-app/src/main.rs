#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod icons;
mod theme;
mod views;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use atelje_core::Config;
use gpui::{
    AppContext, Bounds, Size, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, px,
};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

use crate::app::AteljeApp;
use crate::icons::AteljeAssets;

#[derive(Clone)]
struct LogSink {
    file: Option<Arc<Mutex<File>>>,
}

struct LogWriter {
    file: Option<Arc<Mutex<File>>>,
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        if let Some(f) = &self.file
            && let Ok(mut guard) = f.lock()
        {
            let _ = guard.write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        if let Some(f) = &self.file
            && let Ok(mut guard) = f.lock()
        {
            let _ = guard.flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogSink {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter {
            file: self.file.clone(),
        }
    }
}

fn init_logging() {
    let log_path = Config::log_file_path();
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(&log_path)
        && meta.len() > 2 * 1024 * 1024
    {
        let _ = fs::rename(&log_path, log_path.with_extension("log.old"));
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok()
        .map(|f| Arc::new(Mutex::new(f)));

    let filter = EnvFilter::try_from_env("ATELJE_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new("info"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(LogSink { file })
        .init();

    tracing::info!(log = %log_path.display(), "Atelje started");
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() == 2 && matches!(args[1].to_str(), Some("--version" | "-V")) {
        println!("Atelje {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    init_logging();

    let initial_dir = std::env::args().nth(1).map(PathBuf::from);
    let app = gpui_platform::application().with_assets(AteljeAssets);
    app.run(move |cx| {
        let bounds = Bounds::centered(
            None,
            Size {
                width: px(1380.),
                height: px(880.),
            },
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(Size {
                width: px(960.),
                height: px(640.),
            }),
            titlebar: Some(TitlebarOptions {
                title: Some("Atelje".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("com.chipichapa.Atelje".into()),
            focus: true,
            show: true,
            ..Default::default()
        };

        let dir = initial_dir.clone();
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| AteljeApp::new(dir, window, cx))
        })
        .expect("failed opening Atelje window");
    });

    Ok(())
}
