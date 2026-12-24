//! Ordinary Windows focus recovery. A login-session task starts the same
//! executable with the user's limited token; it never requests elevation.
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use tokio_util::sync::CancellationToken;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, VARIANT_FALSE, VARIANT_TRUE, WAIT_OBJECT_0},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            TaskScheduler::{
                IExecAction, ITaskService, TASK_ACTION_EXEC, TASK_CREATE,
                TASK_LOGON_INTERACTIVE_TOKEN, TASK_RUNLEVEL_LUA, TaskScheduler,
            },
            Threading::{
                CreateEventW, EVENT_MODIFY_STATE, OpenEventW, ResetEvent,
                SYNCHRONIZATION_ACCESS_RIGHTS, SetEvent, WaitForSingleObject,
            },
            Variant::VARIANT,
        },
        UI::Shell::IsUserAnAdmin,
    },
    core::{BSTR, Interface, PCWSTR},
};

use super::{
    active_console_session_id, current_session_id, current_user_sid, focus_standard_desktop,
    foreground_input_restricted, input_desktop_is_default,
};

const LIFETIME: Duration = Duration::from_secs(4);
const WAIT_ACCESS: SYNCHRONIZATION_ACCESS_RIGHTS = SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000);

struct Event(HANDLE);
impl Event {
    fn name(ticket: &str, purpose: &str) -> Vec<u16> {
        format!("Local\\LightOSRemoteInput-{ticket}-{purpose}\0")
            .encode_utf16()
            .collect()
    }
    fn create(ticket: &str, purpose: &str) -> Result<Self> {
        let name = Self::name(ticket, purpose);
        Ok(Self(unsafe {
            CreateEventW(None, true, false, PCWSTR(name.as_ptr()))
        }?))
    }
    fn open(ticket: &str, purpose: &str, access: SYNCHRONIZATION_ACCESS_RIGHTS) -> Result<Self> {
        let name = Self::name(ticket, purpose);
        Ok(Self(unsafe {
            OpenEventW(access, false, PCWSTR(name.as_ptr()))
        }?))
    }
    fn wait(&self, milliseconds: u32) -> bool {
        unsafe { WaitForSingleObject(self.0, milliseconds) == WAIT_OBJECT_0 }
    }
    fn signal(&self) -> Result<()> {
        Ok(unsafe { SetEvent(self.0) }?)
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub(in crate::platform) struct FocusTicket {
    ready: Event,
    allow: Event,
    done: Event,
    stop: CancellationToken,
    until: Instant,
}

impl FocusTicket {
    pub(in crate::platform) fn start(controller: &CancellationToken) -> Result<Self> {
        let session = current_session_id()?;
        ensure!(
            session != 0 && active_console_session_id() == Some(session),
            "not the active Windows console"
        );
        let id = format!("{:032x}", rand::random::<u128>());
        let this = Self {
            ready: Event::create(&id, "ready")?,
            allow: Event::create(&id, "allow")?,
            done: Event::create(&id, "done")?,
            stop: controller.child_token(),
            until: Instant::now() + LIFETIME,
        };
        let stop = this.stop.clone();
        let until = this.until;
        std::thread::Builder::new()
            .name("windows-focus-recovery".into())
            .spawn(move || {
                if let Err(error) = run_task(&id, session, &stop, until) {
                    tracing::debug!(%error, "Windows could not launch the ordinary focus helper");
                    stop.cancel();
                }
            })?;
        Ok(this)
    }

    pub(in crate::platform) fn poll(&self, active: impl FnOnce() -> bool) -> bool {
        if self.stop.is_cancelled() || Instant::now() >= self.until || self.done.wait(0) {
            return false;
        }
        if self.ready.wait(0) {
            // Revalidate at the actual handoff, not only when the task was
            // enqueued. A retired viewer must never move foreground focus.
            if !active() || self.stop.is_cancelled() {
                return false;
            }
            if !self.allow.wait(0) && self.allow.signal().is_err() {
                return false;
            }
        }
        true
    }
}

impl Drop for FocusTicket {
    fn drop(&mut self) {
        self.stop.cancel();
        let _ = unsafe { ResetEvent(self.allow.0) };
    }
}

fn run_task(id: &str, session: u32, stop: &CancellationToken, until: Instant) -> Result<()> {
    if stop.is_cancelled() {
        return Ok(());
    }
    let finished = Event::open(id, "done", WAIT_ACCESS)?;
    let executable = std::env::current_exe()?;
    let owner = BSTR::from(current_user_sid()?);
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    let _apartment = Apartment;
    let empty = VARIANT::default();
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        service.Connect(&empty, &empty, &empty, &empty)?;
        let folder = service.GetFolder(&BSTR::from("\\"))?;
        let definition = service.NewTask(0)?;
        let principal = definition.Principal()?;
        principal.SetUserId(&owner)?;
        principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
        principal.SetRunLevel(TASK_RUNLEVEL_LUA)?;
        let settings = definition.Settings()?;
        settings.SetHidden(VARIANT_TRUE)?;
        settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
        settings.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;
        settings.SetExecutionTimeLimit(&BSTR::from("PT10S"))?;
        let action: IExecAction = definition.Actions()?.Create(TASK_ACTION_EXEC)?.cast()?;
        action.SetPath(&BSTR::from(
            executable.as_os_str().to_string_lossy().as_ref(),
        ))?;
        action.SetArguments(&BSTR::from(format!(
            "windows-input-recovery {session} {id}"
        )))?;
        let name = BSTR::from(format!("LightOS-RemoteInput-{id}"));
        if stop.is_cancelled() || Instant::now() >= until {
            return Ok(());
        }
        // No triggers, passwords, or administrative run level are registered.
        let task = folder.RegisterTaskDefinition(
            &name,
            &definition,
            TASK_CREATE.0,
            &empty,
            &empty,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &empty,
        )?;
        let result = (|| -> Result<()> {
            if stop.is_cancelled() {
                return Ok(());
            }
            let _running = task
                .Run(&empty)
                .context("start ordinary Windows recovery task")?;
            while Instant::now() < until && !stop.is_cancelled() && !finished.wait(80) {}
            Ok(())
        })();
        let cleanup = folder
            .DeleteTask(&name, 0)
            .context("remove temporary Windows recovery task");
        result.and(cleanup)
    }
}

/// Task child: work only in the requested, unlocked console and only when the
/// live controller authorizes this specific invocation via the local events.
pub fn recover_input_focus(session: u32, ticket: String) -> Result<()> {
    ensure!(
        ticket.len() == 32 && ticket.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid recovery ticket"
    );
    ensure!(
        !unsafe { IsUserAnAdmin() }.as_bool(),
        "Windows focus helper must not run elevated"
    );
    let ready = Event::open(&ticket, "ready", EVENT_MODIFY_STATE)?;
    let allow = Event::open(&ticket, "allow", WAIT_ACCESS)?;
    let done = Event::open(&ticket, "done", EVENT_MODIFY_STATE)?;
    let current = || {
        session != 0
            && current_session_id().ok() == Some(session)
            && active_console_session_id() == Some(session)
            && input_desktop_is_default().unwrap_or(false)
    };
    let result = (|| -> Result<()> {
        if !current() {
            return Ok(());
        }
        ready.signal()?;
        if !allow.wait(1_500) {
            return Ok(());
        }
        let permitted = || allow.wait(0) && current() && foreground_input_restricted();
        for _ in 0..5 {
            if !permitted() {
                break;
            }
            if focus_standard_desktop(permitted)?.is_some() {
                break;
            }
            // The original host may have just opened its one Explorer window.
            std::thread::sleep(Duration::from_millis(120));
        }
        Ok(())
    })();
    let _ = done.signal();
    result
}
