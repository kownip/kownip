//! The built-in Usenet downloaders for other apps: the SABnzbd API that Sonarr
//! and Radarr speak ([`sabnzbd`]), and the jobs' folders of the WebDAV share
//! ([`dav`]). Both are ways in to one service, [`jobs::Jobs`].
//!
//! Both are for administrators: a download has no library, so no library grant
//! covers it. The credential is an access key (`moss_files::keys`) of an
//! administrator. Neither exists while kownip does not download (acquisition
//! is off), and each has a switch of its own.
//!
//! kownip's own downloads (the grabs) are in the same engine. The SABnzbd API
//! never lists or deletes them: an app that clears its history must not take a
//! download from kownip. The share shows them too, as it can change nothing.
#![deny(unsafe_code)]

pub mod dav;
pub mod jobs;
pub mod sabnzbd;

#[cfg(test)]
mod dav_tests;
#[cfg(test)]
mod sabnzbd_tests;
#[cfg(test)]
mod testing;
