//! Native Windows 10/11 SystemMediaTransportControls (SMTC) via dynamic WinRT COM (`combase.dll`).
//! Zero external crates: displays album cover, title, artist & media controls in the Windows 11 flyout!
#![allow(non_snake_case, non_camel_case_types)]

use crate::win_ffi::{to_wide, PostMessageW, HWND, WPARAM};
use core::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

pub const SMTC_BTN_PLAY: i32 = 0;
pub const SMTC_BTN_PAUSE: i32 = 1;
pub const SMTC_BTN_STOP: i32 = 2;
pub const SMTC_BTN_NEXT: i32 = 6;
pub const SMTC_BTN_PREVIOUS: i32 = 7;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct GUID {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const IID_IUNKNOWN: GUID = GUID {
    data1: 0x00000000,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_IAGILEOBJECT: GUID = GUID {
    data1: 0x94ea2b94,
    data2: 0xe9cc,
    data3: 0x49e0,
    data4: [0xc0, 0xff, 0xee, 0x64, 0xca, 0x8f, 0x5b, 0x90],
};
const IID_SMTC_INTEROP: GUID = GUID {
    data1: 0xddb0472d,
    data2: 0xc911,
    data3: 0x4a1f,
    data4: [0x86, 0xd9, 0xdc, 0x3d, 0x71, 0xa9, 0x5f, 0x5a],
};
const IID_SMTC: GUID = GUID {
    data1: 0x99fa3ff4,
    data2: 0x1742,
    data3: 0x42a6,
    data4: [0x90, 0x2e, 0x08, 0x7d, 0x41, 0xf9, 0x65, 0xec],
};
const IID_URI_FACTORY: GUID = GUID {
    data1: 0x44a9796f,
    data2: 0x723e,
    data3: 0x4fdf,
    data4: [0xa2, 0x18, 0x03, 0x3e, 0x75, 0xb0, 0xc0, 0x84],
};
const IID_RASR_STATICS: GUID = GUID {
    data1: 0x857309dc,
    data2: 0x3fbf,
    data3: 0x4e7d,
    data4: [0x98, 0x6f, 0xef, 0x3b, 0x1a, 0x07, 0xa9, 0x64],
};
// Exact RFC-4122 v5 WinRT IID for ITypedEventHandler<SystemMediaTransportControls, SystemMediaTransportControlsButtonPressedEventArgs>
const IID_BUTTON_HANDLER: GUID = GUID {
    data1: 0x0557e996,
    data2: 0x7b23,
    data3: 0x5bae,
    data4: [0xaa, 0x81, 0xea, 0x0d, 0x67, 0x11, 0x43, 0xa4],
};

type HSTRING = *mut c_void;
type HRESULT = i32;

type FnRoInitialize = unsafe extern "system" fn(i32) -> HRESULT;
type FnWindowsCreateString = unsafe extern "system" fn(*const u16, u32, *mut HSTRING) -> HRESULT;
type FnWindowsDeleteString = unsafe extern "system" fn(HSTRING) -> HRESULT;
type FnRoGetActivationFactory =
    unsafe extern "system" fn(HSTRING, *const GUID, *mut *mut c_void) -> HRESULT;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(lpLibFileName: *const u16) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const u8) -> *const c_void;
}

struct CombaseFns {
    win_create_str: FnWindowsCreateString,
    win_delete_str: FnWindowsDeleteString,
    ro_get_factory: FnRoGetActivationFactory,
}

impl CombaseFns {
    unsafe fn load() -> Option<Self> {
        let name = to_wide("combase.dll");
        let h = LoadLibraryW(name.as_ptr());
        if h.is_null() {
            return None;
        }
        let ro_init_p = GetProcAddress(h, b"RoInitialize\0".as_ptr());
        let create_p = GetProcAddress(h, b"WindowsCreateString\0".as_ptr());
        let delete_p = GetProcAddress(h, b"WindowsDeleteString\0".as_ptr());
        let factory_p = GetProcAddress(h, b"RoGetActivationFactory\0".as_ptr());
        if ro_init_p.is_null() || create_p.is_null() || delete_p.is_null() || factory_p.is_null() {
            return None;
        }
        let ro_init: FnRoInitialize = core::mem::transmute(ro_init_p);
        let _ = ro_init(0); // RO_INIT_SINGLETHREADED (S_OK or RPC_E_CHANGED_MODE are both fine)
        Some(Self {
            win_create_str: core::mem::transmute(create_p),
            win_delete_str: core::mem::transmute(delete_p),
            ro_get_factory: core::mem::transmute(factory_p),
        })
    }

    unsafe fn make_hstring(&self, s: &str) -> HSTRING {
        let w: Vec<u16> = s.encode_utf16().collect();
        let mut hs: HSTRING = ptr::null_mut();
        if (self.win_create_str)(w.as_ptr(), w.len() as u32, &mut hs) >= 0 {
            hs
        } else {
            ptr::null_mut()
        }
    }

    unsafe fn free_hstring(&self, hs: HSTRING) {
        if !hs.is_null() {
            let _ = (self.win_delete_str)(hs);
        }
    }
}

#[inline]
unsafe fn vtable_fn(obj: *mut c_void, slot: usize) -> *const c_void {
    let vt = *(obj as *const *const *const c_void);
    *vt.add(slot)
}

unsafe fn com_release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = core::mem::transmute(vtable_fn(obj, 2));
        f(obj);
    }
}

// --- COM ButtonPressed Event Handler ---
#[repr(C)]
struct ButtonHandlerVtbl {
    query_interface: unsafe extern "system" fn(*mut ButtonHandlerObj, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut ButtonHandlerObj) -> u32,
    release: unsafe extern "system" fn(*mut ButtonHandlerObj) -> u32,
    invoke: unsafe extern "system" fn(*mut ButtonHandlerObj, *mut c_void, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct ButtonHandlerObj {
    vtbl: *const ButtonHandlerVtbl,
    refs: AtomicU32,
    hwnd: usize,
    msg_id: u32,
}

static BUTTON_HANDLER_VTBL: ButtonHandlerVtbl = ButtonHandlerVtbl {
    query_interface: bh_qi,
    add_ref: bh_add_ref,
    release: bh_release,
    invoke: bh_invoke,
};

unsafe extern "system" fn bh_qi(
    this: *mut ButtonHandlerObj,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || riid.is_null() {
        return -2147467261; // E_POINTER
    }
    let g = *riid;
    if g == IID_IUNKNOWN || g == IID_IAGILEOBJECT || g == IID_BUTTON_HANDLER {
        *ppv = this as *mut c_void;
        bh_add_ref(this);
        0
    } else {
        *ppv = ptr::null_mut();
        -2147467262 // E_NOINTERFACE
    }
}

unsafe extern "system" fn bh_add_ref(this: *mut ButtonHandlerObj) -> u32 {
    (*this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn bh_release(this: *mut ButtonHandlerObj) -> u32 {
    let prev = (*this).refs.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        drop(Box::from_raw(this));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn bh_invoke(
    this: *mut ButtonHandlerObj,
    _sender: *mut c_void,
    args: *mut c_void,
) -> HRESULT {
    if !args.is_null() {
        // ISystemMediaTransportControlsButtonPressedEventArgs::get_Button is slot 6
        let get_btn: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
            core::mem::transmute(vtable_fn(args, 6));
        let mut btn = -1i32;
        if get_btn(args, &mut btn) >= 0 {
            let hwnd = (*this).hwnd as HWND;
            let msg = (*this).msg_id;
            PostMessageW(hwnd, msg, btn as WPARAM, 0);
        }
    }
    0
}

pub struct SmtcController {
    cb: CombaseFns,
    smtc: *mut c_void,
    updater: *mut c_void,
    uri_factory: *mut c_void,
    rasr_statics: *mut c_void,
    token: i64,
}

impl SmtcController {
    pub fn try_new(hwnd: HWND, msg_id: u32) -> Option<Self> {
        unsafe {
            let cb = CombaseFns::load()?;
            let cls = cb.make_hstring("Windows.Media.SystemMediaTransportControls");
            let mut interop: *mut c_void = ptr::null_mut();
            let hr = (cb.ro_get_factory)(cls, &IID_SMTC_INTEROP, &mut interop);
            cb.free_hstring(cls);
            if hr < 0 || interop.is_null() {
                return None;
            }

            // ISystemMediaTransportControlsInterop::GetForWindow (slot 6)
            let get_for_window: unsafe extern "system" fn(
                *mut c_void,
                HWND,
                *const GUID,
                *mut *mut c_void,
            ) -> HRESULT = core::mem::transmute(vtable_fn(interop, 6));
            let mut smtc: *mut c_void = ptr::null_mut();
            let hr2 = get_for_window(interop, hwnd, &IID_SMTC, &mut smtc);
            com_release(interop);
            if hr2 < 0 || smtc.is_null() {
                return None;
            }

            // Enable SMTC & standard media buttons
            let put_bool = |slot: usize, val: bool| {
                let f: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT =
                    core::mem::transmute(vtable_fn(smtc, slot));
                let _ = f(smtc, if val { 1 } else { 0 });
            };
            put_bool(11, true); // put_IsEnabled
            put_bool(13, true); // put_IsPlayEnabled
            put_bool(15, true); // put_IsStopEnabled
            put_bool(17, true); // put_IsPauseEnabled
            put_bool(25, true); // put_IsPreviousEnabled
            put_bool(27, true); // put_IsNextEnabled

            // get_DisplayUpdater (slot 8)
            let get_updater: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
                core::mem::transmute(vtable_fn(smtc, 8));
            let mut updater: *mut c_void = ptr::null_mut();
            if get_updater(smtc, &mut updater) < 0 || updater.is_null() {
                com_release(smtc);
                return None;
            }

            // Register ButtonPressed handler (slot 32)
            let handler = Box::into_raw(Box::new(ButtonHandlerObj {
                vtbl: &BUTTON_HANDLER_VTBL,
                refs: AtomicU32::new(1),
                hwnd: hwnd as usize,
                msg_id,
            }));
            let add_btn: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT =
                core::mem::transmute(vtable_fn(smtc, 32));
            let mut token = 0i64;
            let _ = add_btn(smtc, handler as *mut c_void, &mut token);
            bh_release(handler);

            // Optional URI + RandomAccessStreamReference factories for album cover thumbnails
            let mut uri_factory: *mut c_void = ptr::null_mut();
            let u_cls = cb.make_hstring("Windows.Foundation.Uri");
            let _ = (cb.ro_get_factory)(u_cls, &IID_URI_FACTORY, &mut uri_factory);
            cb.free_hstring(u_cls);

            let mut rasr_statics: *mut c_void = ptr::null_mut();
            let r_cls = cb.make_hstring("Windows.Storage.Streams.RandomAccessStreamReference");
            let _ = (cb.ro_get_factory)(r_cls, &IID_RASR_STATICS, &mut rasr_statics);
            cb.free_hstring(r_cls);

            Some(Self {
                cb,
                smtc,
                updater,
                uri_factory,
                rasr_statics,
                token,
            })
        }
    }

    pub fn set_status(&self, is_playing: bool, is_paused: bool) {
        unsafe {
            // MediaPlaybackStatus: 2=Stopped, 3=Playing, 4=Paused
            let status = if is_playing {
                3
            } else if is_paused {
                4
            } else {
                2
            };
            let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
                core::mem::transmute(vtable_fn(self.smtc, 7));
            let _ = f(self.smtc, status);
        }
    }

    pub fn set_metadata(&self, title: &str, artist: &str, album: &str, cover_url: Option<&str>) {
        unsafe {
            // put_Type(1 /* MediaPlaybackType::Music */) — slot 7
            let put_type: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
                core::mem::transmute(vtable_fn(self.updater, 7));
            let _ = put_type(self.updater, 1);

            // get_MusicProperties — slot 12
            let get_props: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
                core::mem::transmute(vtable_fn(self.updater, 12));
            let mut props: *mut c_void = ptr::null_mut();
            if get_props(self.updater, &mut props) >= 0 && !props.is_null() {
                let put_title: unsafe extern "system" fn(*mut c_void, HSTRING) -> HRESULT =
                    core::mem::transmute(vtable_fn(props, 7));
                let put_alb_art: unsafe extern "system" fn(*mut c_void, HSTRING) -> HRESULT =
                    core::mem::transmute(vtable_fn(props, 9));
                let put_artist: unsafe extern "system" fn(*mut c_void, HSTRING) -> HRESULT =
                    core::mem::transmute(vtable_fn(props, 11));

                let ht = self.cb.make_hstring(title);
                let ha = self.cb.make_hstring(artist);
                let hb = self.cb.make_hstring(album);
                let _ = put_title(props, ht);
                let _ = put_artist(props, ha);
                if !album.is_empty() {
                    let _ = put_alb_art(props, hb);
                }
                self.cb.free_hstring(ht);
                self.cb.free_hstring(ha);
                self.cb.free_hstring(hb);
                com_release(props);
            }

            // Set remote cover thumbnail via RandomAccessStreamReference::CreateFromUri
            if !self.uri_factory.is_null() && !self.rasr_statics.is_null() {
                let put_thumb: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT =
                    core::mem::transmute(vtable_fn(self.updater, 11));
                if let Some(url) = cover_url.filter(|u| u.starts_with("https://")) {
                    let create_uri: unsafe extern "system" fn(*mut c_void, HSTRING, *mut *mut c_void) -> HRESULT =
                        core::mem::transmute(vtable_fn(self.uri_factory, 6));
                    let hu = self.cb.make_hstring(url);
                    let mut uri_obj: *mut c_void = ptr::null_mut();
                    if create_uri(self.uri_factory, hu, &mut uri_obj) >= 0 && !uri_obj.is_null() {
                        // CreateFromUri is slot 7 on IRandomAccessStreamReferenceStatics (slot 6 is CreateFromFile)
                        let create_rasr: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT =
                            core::mem::transmute(vtable_fn(self.rasr_statics, 7));
                        let mut rasr: *mut c_void = ptr::null_mut();
                        if create_rasr(self.rasr_statics, uri_obj, &mut rasr) >= 0 && !rasr.is_null() {
                            let _ = put_thumb(self.updater, rasr);
                            com_release(rasr);
                        }
                        com_release(uri_obj);
                    }
                    self.cb.free_hstring(hu);
                } else {
                    let _ = put_thumb(self.updater, ptr::null_mut());
                }
            }

            // DisplayUpdater::Update() — slot 17
            let upd: unsafe extern "system" fn(*mut c_void) -> HRESULT =
                core::mem::transmute(vtable_fn(self.updater, 17));
            let _ = upd(self.updater);
        }
    }
}

impl Drop for SmtcController {
    fn drop(&mut self) {
        unsafe {
            if self.token != 0 && !self.smtc.is_null() {
                let rem: unsafe extern "system" fn(*mut c_void, i64) -> HRESULT =
                    core::mem::transmute(vtable_fn(self.smtc, 33));
                let _ = rem(self.smtc, self.token);
            }
            com_release(self.rasr_statics);
            com_release(self.uri_factory);
            com_release(self.updater);
            com_release(self.smtc);
        }
    }
}
