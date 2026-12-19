//! moss-jobs: background work. The task queue and its scheduler
//! ([`tasks`]), the registry of what runs on a schedule and its runs, shown
//! on the Schedules page ([`schedules`]), the state of the services that are
//! on or off ([`services`]), and the one loop every timer runs ([`timer`]). The recurrence rules themselves are
//! `moss_platform::schedule`; admin's jobs API is in moss-admin.
#![deny(unsafe_code)]

pub mod schedules;
pub mod services;
pub mod tasks;
pub mod timer;
