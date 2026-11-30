//! Работа с iPod: чтение/запись iTunesDB и ArtworkDB (порт Python-версии).

pub mod artwork;
pub mod db;
pub mod library;
pub mod models;
pub mod sort;
pub mod transfer;
pub mod txn;
#[cfg(windows)]
pub mod usb;
pub mod writer;
