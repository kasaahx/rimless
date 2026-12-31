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

pub fn start(tx: mpsc::Sender<CapturedEvent>, safety: CaptureSafety) {
    std::thread::spawn(move || {
        for line in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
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
