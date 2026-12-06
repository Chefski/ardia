#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

pub use linux::{
    ATTACHED_NEEDS_X11, FdInterest, HostLoop, HostWatch, HostWaylandDisplay, NativeViewFrame,
    NativeViewNotice, attached_linux_platform, current_platform, linux_platform,
};
#[cfg(feature = "wayland")]
pub use linux::{WaylandShellSurfaces, wayland_shell_surfaces};
