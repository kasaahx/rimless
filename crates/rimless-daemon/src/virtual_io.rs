//! Local test pipes for a virtual-only daemon. Never linked with a native backend.
use rimless_driver::{
    virtual_driver::VirtualDriver, CaptureSafety, CapturedEvent, InputSink, Result,
};
use rimless_proto::{DisplayDescriptor, InputEvent, LogicalRect, OsKind, PhysicalSizeMm};
use std::io::BufRead;
use tokio::sync::mpsc;

// Never let an additive Cargo feature silently connect synthetic input to a real desktop.
const _: () = assert!(!rimless_driver::virtual_driver::NATIVE_LINKED);

pub fn profile() -> (OsKind, Vec<DisplayDescriptor>) {
    if let Ok(port) = std::env::var("RIMLESS_TEST_UDP_PORT") {
        rimless_net::session::TEST_RELAY
            .get_or_init(|| port.parse().expect("invalid test relay port"));
    }
    let os = match std::env::var("RIMLESS_TEST_OS").as_deref() {
        Ok("windows") => OsKind::Windows,
        _ => OsKind::MacOS,
    };
    (
        os,
        vec![DisplayDescriptor {
            display_id: "virtual-primary".into(),
            name: "Virtual display".into(),
            primary: true,
            logical_rect: LogicalRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            dpi_scale: 1.,
            physical_mm: PhysicalSizeMm {
                width_mm: 520.,
                height_mm: 292.5,
            },
        }],
    )
}

pub fn start(tx: mpsc::Sender<CapturedEvent>, safety: CaptureSafety, board: Board) {
    std::thread::spawn(move || {
        for line in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Some(raw) = line.strip_prefix("COPY ") {
                let value = serde_json::from_str::<CopyRequest>(raw).expect("invalid virtual copy");
                board.copy(value);
                continue;
            }
            let Ok((event, pos)) = serde_json::from_str::<(InputEvent, Option<(i32, i32)>)>(&line)
            else {
                eprintln!("Invalid virtual input");
                break;
            };
            if tx
                .blocking_send(CapturedEvent::with_epoch(
                    event,
                    pos,
                    safety.capture_epoch(),
                ))
                .is_err()
            {
                break;
            }
        }
    });
}

pub struct Injector(pub VirtualDriver);
impl Injector {
    pub fn set_cursor_pos(&mut self, x: i32, y: i32) {
        self.0
            .capture(InputEvent::MouseMoveAbs { x, y }, Some((x, y)));
    }
    pub fn inject(&mut self, event: InputEvent) -> Result<()> {
        self.deliver(event, None)
    }
}
impl InputSink for Injector {
    fn cursor(&self) -> (i32, i32) {
        self.0.cursor()
    }
    fn reset_modifiers(&mut self) {
        self.0.reset_modifiers();
    }
    fn deliver(&mut self, event: InputEvent, sender: Option<OsKind>) -> Result<()> {
        self.0.deliver(event, sender)?;
        self.0.take_output();
        let observation = (
            event,
            sender,
            self.0.held_keys().len(),
            self.0.held_buttons().len(),
        );
        println!(
            "RIMLESS_OUTPUT {}",
            serde_json::to_string(&observation).unwrap()
        );
        Ok(())
    }
}

use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(serde::Deserialize)]
enum CopyRequest {
    Clear,
    PublishText(String),
    Text(String),
    ConcealedText(String),
    Html(String, Option<String>),
    Png(Vec<u8>),
    File,
}

#[derive(Default)]
struct Contents {
    text: Option<String>,
    concealed: bool,
    html: Option<String>,
    png: Option<Vec<u8>>,
    files: Vec<PathBuf>,
}

#[derive(Clone, Default)]
pub struct Board(Arc<Mutex<(i64, Contents)>>);

impl Board {
    fn copy(&self, request: CopyRequest) {
        let mut value = Contents::default();
        match request {
            CopyRequest::Clear => {}
            CopyRequest::PublishText(t) => {
                // NSPasteboard advances changeCount on clear, not on publication.
                let mut state = self.0.lock().unwrap();
                assert!(state.1.text.is_none());
                state.1.text = Some(t);
                Self::report(&state.1, "local");
                return;
            }
            CopyRequest::Text(t) => value.text = Some(t),
            CopyRequest::ConcealedText(t) => {
                value.text = Some(t);
                value.concealed = true;
            }
            CopyRequest::Html(h, t) => {
                value.html = Some(h);
                value.text = t;
            }
            CopyRequest::Png(p) => value.png = Some(p),
            CopyRequest::File => value.files.push(
                PathBuf::from(std::env::var_os("HOME").expect("isolated home"))
                    .join("测试-file.bin"),
            ),
        }
        self.store(value, "local");
    }

    fn store(&self, value: Contents, origin: &str) {
        let mut state = self.0.lock().unwrap();
        state.0 += 1;
        state.1 = value;
        Self::report(&state.1, origin);
    }

    fn report(stored: &Contents, origin: &str) {
        fn digest(data: &[u8]) -> String {
            format!("{:x}", Sha256::digest(data))
        }
        let summary = serde_json::json!({
            "origin":origin,
            "text":stored.text.as_ref().map(|v|digest(v.as_bytes())),
            "html":stored.html.as_ref().map(|v|digest(v.as_bytes())),
            "png":stored.png.as_deref().map(digest),
            "files":stored.files.len()
        });
        println!("RIMLESS_CLIPBOARD {summary}");
    }

    pub fn change_count(&self) -> Option<i64> {
        Some(self.0.lock().unwrap().0)
    }
    pub fn is_concealed(&self) -> bool {
        self.0.lock().unwrap().1.concealed
    }
    pub fn text(&self) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().1.text.clone())
    }
    pub fn html(&self) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().1.html.clone())
    }
    pub fn image_png(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().1.png.clone())
    }
    pub fn files(&self) -> Result<Vec<PathBuf>> {
        Ok(self.0.lock().unwrap().1.files.clone())
    }
    pub fn set_text(&self, text: &str) -> Result<()> {
        self.store(
            Contents {
                text: Some(text.to_owned()),
                ..Default::default()
            },
            "remote",
        );
        Ok(())
    }
    pub fn set_html(&self, html: &str, plain: Option<&str>) -> Result<()> {
        self.store(
            Contents {
                html: Some(html.to_owned()),
                text: plain.map(str::to_owned),
                ..Default::default()
            },
            "remote",
        );
        Ok(())
    }
    pub fn set_image_png(&self, png: &[u8]) -> Result<()> {
        self.store(
            Contents {
                png: Some(png.to_vec()),
                ..Default::default()
            },
            "remote",
        );
        Ok(())
    }
    pub fn set_files(&self, paths: &[PathBuf]) -> Result<()> {
        self.store(
            Contents {
                files: paths.to_vec(),
                ..Default::default()
            },
            "remote",
        );
        Ok(())
    }
}
