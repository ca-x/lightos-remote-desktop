//! Only report focus metadata on an authorized, unlocked desktop. No accessible
//! names, field values, document contents, or window titles leave the host.
use crate::backend::DesktopBackend;
use std::time::Duration;
use tokio::sync::watch;

#[derive(Default)]
pub(crate) struct Focus {
    pub kind: i32,
    pub rect: [i32; 4],
}

pub(crate) fn allowed(backend: &dyn DesktopBackend) -> bool {
    !backend.paused()
        && !backend.is_stopped()
        && backend.lock_screen_epoch().is_none()
        && !backend.windows_consent()
        && !backend.windows_protected_desktop()
        && !backend.windows_input_restricted()
}

pub(crate) type Response = (u64, u64, Focus);

pub(crate) fn service(
    state: &crate::server::AppState,
) -> (watch::Sender<u64>, watch::Receiver<Response>) {
    let backend = state.backend.clone();
    // Use the selected session for both physical and private desktops.
    // The transport's ambient D-Bus might belong to another login.
    #[cfg(target_os = "linux")]
    let address = state
        .session
        .lock()
        .ok()
        .and_then(|s| s.accessibility_bus());
    #[cfg(not(target_os = "linux"))]
    let address: Option<String> = None;
    let (requests, mut incoming) = watch::channel(0);
    let (results, outgoing) = watch::channel((0, 0, Focus::default()));
    tokio::spawn(async move {
        while incoming.changed().await.is_ok() {
            tokio::time::sleep(Duration::from_millis(125)).await;
            let id = *incoming.borrow_and_update();
            let epoch = backend.privacy_epoch();
            if !allowed(&*backend) || results.is_closed() {
                continue;
            }
            let focus = tokio::select! {
                _ = results.closed() => return,
                result = tokio::time::timeout(Duration::from_millis(900), probe(address.as_deref())) =>
                    result.ok().flatten().unwrap_or_default()
            };
            if results.send((id, epoch, focus)).is_err() {
                return;
            }
        }
    });
    (requests, outgoing)
}

#[cfg(any(windows, target_os = "macos"))]
async fn probe(_: Option<&str>) -> Option<Focus> {
    // A stalled accessibility provider must not occupy another worker per probe.
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = LIMIT.try_acquire().ok()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        unsafe extern "C" {
            fn lrd_text_focus(rect: *mut i32) -> i32;
        }
        let mut rect = [0; 4];
        let kind = unsafe { lrd_text_focus(rect.as_mut_ptr()) };
        Focus { kind, rect }
    })
    .await
    .ok()
}

#[cfg(target_os = "linux")]
async fn probe(bus_address: Option<&str>) -> Option<Focus> {
    use zbus::{Proxy, connection::Builder, zvariant::OwnedObjectPath};
    type Node = (String, OwnedObjectPath);
    let bus = Builder::address(bus_address?).ok()?.build().await.ok()?;
    let registry = Proxy::new(&bus, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
        .await
        .ok()?;
    let address: String = registry.call("GetAddress", &()).await.ok()?;
    if !address.starts_with("unix:") {
        return None;
    }
    let at = Builder::address(address.as_str())
        .ok()?
        .build()
        .await
        .ok()?;
    let root = Proxy::new(
        &at,
        "org.a11y.atspi.Registry",
        "/org/a11y/atspi/accessible/root",
        "org.a11y.atspi.Accessible",
    )
    .await
    .ok()?;
    let apps: Vec<Node> = root.call("GetChildren", &()).await.ok()?;
    let mut pending = std::collections::VecDeque::new();
    pending.extend(apps.into_iter().take(64).map(|node| (node, 0)));
    for _ in 0..512 {
        let ((name, path), depth) = pending.pop_front()?;
        let Ok(node) = Proxy::new(
            &at,
            name.as_str(),
            path.as_str(),
            "org.a11y.atspi.Accessible",
        )
        .await
        else {
            continue;
        };
        let Ok(state) = node.call::<_, _, Vec<u32>>("GetState", &()).await else {
            continue;
        };
        let bits = state.first().copied().unwrap_or_default();
        // AT-SPI ACTIVE, EDITABLE and FOCUSED. Skip inactive top-level windows.
        if depth == 1 && bits & ((1 << 1) | (1 << 12)) == 0 {
            continue;
        }
        if bits & (1 << 12) != 0 && bits & (1 << 7) != 0 {
            // Qt and GTK can expose the same password role as "text" or
            // "text box". The AT-SPI role ID is toolkit-independent.
            const ATSPI_ROLE_PASSWORD_TEXT: u32 = 40;
            let role: u32 = node.call("GetRole", &()).await.ok()?;
            let component = Proxy::new(
                &at,
                name.as_str(),
                path.as_str(),
                "org.a11y.atspi.Component",
            )
            .await
            .ok()?;
            let (x, y, w, h): (i32, i32, i32, i32) = component
                .call("GetExtents", &(0u32,))
                .await
                .unwrap_or_default();
            return Some(Focus {
                kind: if role == ATSPI_ROLE_PASSWORD_TEXT {
                    2
                } else {
                    1
                },
                rect: [x, y, w, h],
            });
        }
        if depth < 32 && pending.len() < 512 {
            if let Ok(children) = node.call::<_, _, Vec<Node>>("GetChildren", &()).await {
                pending.extend(
                    children
                        .into_iter()
                        .take(512 - pending.len())
                        .map(|node| (node, depth + 1)),
                );
            }
        }
    }
    None
}
