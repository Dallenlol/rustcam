//! [INPUT]: depends on SOURCE_CLSID from rustcam_proto; depends on activator.rs for the class it creates
//! [OUTPUT]: provides the DLL exports DllGetClassObject and DllCanUnloadNow; provides ModuleRef, Shared, guarded, lock, post, new_attributes and pin_module to its modules
//! [POS]: the COM entry of the virtual camera; the Windows camera service loads it in session 0, next to the user's other cameras
//! [PROTOCOL]: Update this header on change, then check AGENTS.md
//
// The object model, the attributes and the event order follow two MIT-licensed samples:
// github.com/smourier/VCamSample and the VirtualCamera sample in github.com/microsoft/Windows-Camera.

mod activator;
mod feed;
mod session;
mod source;
mod stream;

use activator::Activator;
use rustcam_proto::SOURCE_CLSID;
use std::ffi::c_void;
use std::ops::Deref;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::*;

// ------------------------------------------------------------------ exports
/// # Safety
/// COM calls this with a readable `clsid` and `iid` and a writable `object`.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, iid: *const GUID, object: *mut *mut c_void) -> HRESULT {
    guarded(|| unsafe {
        if clsid.is_null() || object.is_null() {
            return Err(E_POINTER.into());
        }
        *object = std::ptr::null_mut();
        if *clsid != GUID::from_u128(SOURCE_CLSID) {
            return Err(CLASS_E_CLASSNOTAVAILABLE.into());
        }
        let factory: IClassFactory = Factory { _module: ModuleRef::new() }.into();
        factory.query(iid, object).ok()
    })
    .into()
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if LIVE_OBJECTS.load(Ordering::Acquire) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[implement(IClassFactory)]
struct Factory {
    _module: ModuleRef,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        guarded(|| unsafe {
            if object.is_null() {
                return Err(E_POINTER.into());
            }
            *object = std::ptr::null_mut();
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let activator: IMFActivate = Activator::new()?.into();
            activator.query(iid, object).ok()
        })
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        if lock.as_bool() {
            LIVE_OBJECTS.fetch_add(1, Ordering::AcqRel);
        } else {
            LIVE_OBJECTS.fetch_sub(1, Ordering::AcqRel);
        }
        Ok(())
    }
}

// ----------------------------------------------------------- module lifetime
static LIVE_OBJECTS: AtomicUsize = AtomicUsize::new(0);

/// Every COM object holds one, so COM unloads the DLL only when none is left.
struct ModuleRef(());

impl ModuleRef {
    fn new() -> Self {
        LIVE_OBJECTS.fetch_add(1, Ordering::AcqRel);
        Self(())
    }
}

impl Drop for ModuleRef {
    fn drop(&mut self) {
        LIVE_OBJECTS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Keeps the DLL loaded until the process ends. A stream needs this because its threads
/// outlive the COM objects by some milliseconds, and COM can unload without asking when the
/// host leaves its last apartment.
fn pin_module() -> Result<()> {
    let inside = PCWSTR(pin_module as *const () as *const u16);
    let mut module = HMODULE::default();
    unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, inside, &mut module) }
}

// ------------------------------------------------------------------ helpers
/// A Media Foundation interface that several threads use.
struct Shared<T>(T);

// SAFETY: used only for attribute stores, event queues, descriptors, media types, sample
// allocators, sample tokens and weak references to our own agile source. Media Foundation
// documents its objects as free-threaded and calls them from its own worker threads.
unsafe impl<T> Send for Shared<T> {}
unsafe impl<T> Sync for Shared<T> {}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// Turns a panic into an error: an unwind that reaches a COM method ends the whole service.
fn guarded<T>(body: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Queues an event. Callers hold no lock: the receiver can call back into the source.
fn post(events: &IMFMediaEventQueue, kind: MF_EVENT_TYPE, status: HRESULT, value: *const PROPVARIANT) -> Result<()> {
    unsafe { events.QueueEventParamVar(kind.0 as u32, &GUID::zeroed(), status, value) }
}

fn new_attributes() -> Result<IMFAttributes> {
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, 4)? };
    attributes.ok_or_else(|| E_UNEXPECTED.into())
}
