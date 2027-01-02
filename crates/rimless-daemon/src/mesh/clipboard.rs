//! Per-hub clipboard boundary. Polling, generation changes, echo suppression,
//! transport and the apply queue stay in the hub for both implementations.
use rimless_driver::Result;
#[cfg(not(virtual_only))]
use std::path::PathBuf;

#[cfg(virtual_only)]
pub(super) use crate::virtual_io::Board as Clipboard;

#[cfg(not(virtual_only))]
#[derive(Clone, Default)]
pub(super) struct Clipboard {}

impl Clipboard {
    pub(super) async fn read<T: Send + 'static>(
        &self,
        read: fn(&Self) -> Result<T>,
    ) -> std::result::Result<Result<T>, tokio::task::JoinError> {
        let board = self.clone();
        tokio::task::spawn_blocking(move || read(&board)).await
    }
}

#[cfg(not(virtual_only))]
impl Clipboard {
    pub(super) fn change_count(&self) -> Option<i64> {
        rimless_driver::clipboard_change_count()
    }
    pub(super) fn is_concealed(&self) -> bool {
        rimless_driver::is_clipboard_concealed()
    }
    pub(super) fn text(&self) -> Result<Option<String>> {
        rimless_driver::get_clipboard_text()
    }
    pub(super) fn html(&self) -> Result<Option<String>> {
        rimless_driver::get_clipboard_html()
    }
    pub(super) fn image_png(&self) -> Result<Option<Vec<u8>>> {
        rimless_driver::get_clipboard_image_png()
    }
    pub(super) fn files(&self) -> Result<Vec<PathBuf>> {
        rimless_driver::get_clipboard_files()
    }
    pub(super) fn set_text(&self, text: &str) -> Result<()> {
        rimless_driver::set_clipboard_text(text)
    }
    pub(super) fn set_html(&self, html: &str, plain: Option<&str>) -> Result<()> {
        rimless_driver::set_clipboard_html(html, plain)
    }
    pub(super) fn set_image_png(&self, png: &[u8]) -> Result<()> {
        rimless_driver::set_clipboard_image_png(png)
    }
    pub(super) fn set_files(&self, paths: &[PathBuf]) -> Result<()> {
        rimless_driver::set_clipboard_files(paths)
    }
}
