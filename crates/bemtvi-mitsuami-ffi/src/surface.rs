//! A GPU surface's native handles, for the renderer: what an app gets through the
//! platform's surface extension (`MIMI_ROP_wayland_surface`, …), which an instance that
//! enables the editor enables with it (`EXTENSION.uses`).

use std::ffi::CStr;
use std::ptr::NonNull;

use mitsuami_sys::extensions::{
    appkit_surface, wayland_surface, win32_surface, xcb_surface, xlib_surface,
};
use mitsuami_sys::*;
use raw_window_handle::{
    AppKitDisplayHandle, AppKitWindowHandle, DisplayHandle, HandleError, HasDisplayHandle,
    HasWindowHandle, RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
    Win32WindowHandle, WindowHandle, WindowsDisplayHandle, XcbDisplayHandle, XcbWindowHandle,
    XlibDisplayHandle, XlibWindowHandle,
};

/// An acquired surface's handles. They're valid while the surface is acquired, which the
/// editor keeps it until its renderer is gone.
pub(crate) struct Native {
    window: RawWindowHandle,
    display: RawDisplayHandle,
}

// The handles name the platform's objects, which the renderer's own thread may use, as
// mitsuami's surface handle lets it.
unsafe impl Send for Native {}
unsafe impl Sync for Native {}

impl HasWindowHandle for Native {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: valid while the surface is acquired.
        Ok(unsafe { WindowHandle::borrow_raw(self.window) })
    }
}

impl HasDisplayHandle for Native {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(unsafe { DisplayHandle::borrow_raw(self.display) })
    }
}

/// The handles of `surface`, acquired on `node`; `None` where there are none to draw on
/// (mitsuami's headless backend), or the library hasn't the platform's surface
/// extension, which is said.
pub(crate) fn native(
    instance: MimiInstance,
    node: MimiNode,
    surface: MimiSurface,
) -> Option<Native> {
    let api = api();
    let mut platform = MIMI_SURFACE_PLATFORM_UNKNOWN;
    if unsafe { (api.mimiGetSurfacePlatform)(surface, &mut platform) } != MIMI_SUCCESS {
        return None;
    }
    // The extension's functions, or why the editor shows nothing.
    fn enabled<F>(
        instance: MimiInstance,
        node: MimiNode,
        name: &CStr,
        load: impl FnOnce(MimiInstance) -> Result<F, MimiResult>,
    ) -> Option<F> {
        load(instance)
            .inspect_err(|_| {
                let name = name.to_string_lossy();
                say(
                    instance,
                    MIMI_DEBUG_MESSAGE_SEVERITY_WARNING_BIT,
                    c"mimiCreateEditorBTV",
                    "surface-extension",
                    MIMI_SUCCESS,
                    &format!("the editor draws on its surface through {name}, which this library hasn't: it shows nothing"),
                    node,
                );
            })
            .ok()
    }
    let (window, display) = match platform {
        MIMI_SURFACE_PLATFORM_WAYLAND => {
            let f = enabled(
                instance,
                node,
                wayland_surface::EXTENSION_NAME,
                wayland_surface::Functions::load,
            )?;
            let mut h = wayland_surface::MimiWaylandSurfaceROP::default();
            ok(unsafe { (f.mimiGetWaylandSurfaceROP)(surface, &mut h) }).ok()?;
            (
                RawWindowHandle::Wayland(WaylandWindowHandle::new(NonNull::new(h.surface)?)),
                RawDisplayHandle::Wayland(WaylandDisplayHandle::new(NonNull::new(h.display)?)),
            )
        }
        MIMI_SURFACE_PLATFORM_XLIB => {
            let f = enabled(
                instance,
                node,
                xlib_surface::EXTENSION_NAME,
                xlib_surface::Functions::load,
            )?;
            let mut h = xlib_surface::MimiXlibSurfaceROP::default();
            ok(unsafe { (f.mimiGetXlibSurfaceROP)(surface, &mut h) }).ok()?;
            (
                RawWindowHandle::Xlib(XlibWindowHandle::new(h.window as _)),
                RawDisplayHandle::Xlib(XlibDisplayHandle::new(NonNull::new(h.display), 0)),
            )
        }
        MIMI_SURFACE_PLATFORM_XCB => {
            let f = enabled(
                instance,
                node,
                xcb_surface::EXTENSION_NAME,
                xcb_surface::Functions::load,
            )?;
            let mut h = xcb_surface::MimiXcbSurfaceROP::default();
            ok(unsafe { (f.mimiGetXcbSurfaceROP)(surface, &mut h) }).ok()?;
            (
                RawWindowHandle::Xcb(XcbWindowHandle::new(std::num::NonZeroU32::new(h.window)?)),
                RawDisplayHandle::Xcb(XcbDisplayHandle::new(NonNull::new(h.connection), 0)),
            )
        }
        MIMI_SURFACE_PLATFORM_APPKIT => {
            let f = enabled(
                instance,
                node,
                appkit_surface::EXTENSION_NAME,
                appkit_surface::Functions::load,
            )?;
            let mut h = appkit_surface::MimiAppKitSurfaceROP::default();
            ok(unsafe { (f.mimiGetAppKitSurfaceROP)(surface, &mut h) }).ok()?;
            (
                RawWindowHandle::AppKit(AppKitWindowHandle::new(NonNull::new(h.view)?)),
                RawDisplayHandle::AppKit(AppKitDisplayHandle::new()),
            )
        }
        MIMI_SURFACE_PLATFORM_WIN32 => {
            let f = enabled(
                instance,
                node,
                win32_surface::EXTENSION_NAME,
                win32_surface::Functions::load,
            )?;
            let mut h = win32_surface::MimiWin32SurfaceROP::default();
            ok(unsafe { (f.mimiGetWin32SurfaceROP)(surface, &mut h) }).ok()?;
            let mut window = Win32WindowHandle::new(std::num::NonZeroIsize::new(h.hwnd as isize)?);
            window.hinstance = std::num::NonZeroIsize::new(h.hinstance as isize);
            (
                RawWindowHandle::Win32(window),
                RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
            )
        }
        _ => return None,
    };
    Some(Native { window, display })
}
