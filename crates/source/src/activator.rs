//! [INPUT]: depends on source::create for the camera; depends on new_attributes, guarded, ModuleRef and Shared from lib.rs
//! [OUTPUT]: provides Activator, the COM class behind SOURCE_CLSID
//! [POS]: the object the camera service creates first; it stores the service's attributes and hands them to each new source
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::{guarded, new_attributes, source, ModuleRef, Shared};
use rustcam_proto::SOURCE_CLSID;
use std::ffi::c_void;
use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

#[implement(IMFActivate)]
pub struct Activator {
    store: Shared<IMFAttributes>,
    _module: ModuleRef,
}

impl Activator {
    pub fn new() -> Result<Self> {
        let store = new_attributes()?;
        unsafe {
            store.SetUINT32(&MF_VIRTUALCAMERA_PROVIDE_ASSOCIATED_CAMERA_SOURCES, 1)?;
            store.SetGUID(&MFT_TRANSFORM_CLSID_Attribute, &GUID::from_u128(SOURCE_CLSID))?;
        }
        Ok(Self { store: Shared(store), _module: ModuleRef::new() })
    }
}

impl IMFActivate_Impl for Activator_Impl {
    /// Each call builds a new source, because a source cannot restart after Shutdown.
    fn ActivateObject(&self, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        guarded(|| unsafe {
            if object.is_null() {
                return Err(E_POINTER.into());
            }
            *object = std::ptr::null_mut();
            source::create(&self.store)?.query(iid, object).ok()
        })
    }

    fn ShutdownObject(&self) -> Result<()> {
        Ok(())
    }

    fn DetachObject(&self) -> Result<()> {
        Ok(())
    }
}

/// Calls a store method through its vtable, for signatures whose raw pointers the safe
/// wrapper would turn into slices or types.
macro_rules! raw {
    ($self:ident.$method:ident($($arg:expr),*)) => {
        unsafe { ($self.store.vtable().$method)($self.store.as_raw(), $($arg),*).ok() }
    };
}

/// Pure delegation to the inner store.
impl IMFAttributes_Impl for Activator_Impl {
    fn GetItem(&self, key: *const GUID, value: *mut PROPVARIANT) -> Result<()> {
        raw!(self.GetItem(key, value))
    }
    fn GetItemType(&self, key: *const GUID) -> Result<MF_ATTRIBUTE_TYPE> {
        unsafe { self.store.GetItemType(key) }
    }
    fn CompareItem(&self, key: *const GUID, value: *const PROPVARIANT) -> Result<BOOL> {
        unsafe { self.store.CompareItem(key, value) }
    }
    fn Compare(&self, theirs: Ref<IMFAttributes>, kind: MF_ATTRIBUTES_MATCH_TYPE) -> Result<BOOL> {
        unsafe { self.store.Compare(theirs.as_ref(), kind) }
    }
    fn GetUINT32(&self, key: *const GUID) -> Result<u32> {
        unsafe { self.store.GetUINT32(key) }
    }
    fn GetUINT64(&self, key: *const GUID) -> Result<u64> {
        unsafe { self.store.GetUINT64(key) }
    }
    fn GetDouble(&self, key: *const GUID) -> Result<f64> {
        unsafe { self.store.GetDouble(key) }
    }
    fn GetGUID(&self, key: *const GUID) -> Result<GUID> {
        unsafe { self.store.GetGUID(key) }
    }
    fn GetStringLength(&self, key: *const GUID) -> Result<u32> {
        unsafe { self.store.GetStringLength(key) }
    }
    fn GetString(&self, key: *const GUID, value: PWSTR, size: u32, length: *mut u32) -> Result<()> {
        raw!(self.GetString(key, value, size, length))
    }
    fn GetAllocatedString(&self, key: *const GUID, value: *mut PWSTR, length: *mut u32) -> Result<()> {
        raw!(self.GetAllocatedString(key, value, length))
    }
    fn GetBlobSize(&self, key: *const GUID) -> Result<u32> {
        unsafe { self.store.GetBlobSize(key) }
    }
    fn GetBlob(&self, key: *const GUID, value: *mut u8, size: u32, length: *mut u32) -> Result<()> {
        raw!(self.GetBlob(key, value, size, length))
    }
    fn GetAllocatedBlob(&self, key: *const GUID, value: *mut *mut u8, length: *mut u32) -> Result<()> {
        raw!(self.GetAllocatedBlob(key, value, length))
    }
    fn GetUnknown(&self, key: *const GUID, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        raw!(self.GetUnknown(key, iid, object))
    }
    fn SetItem(&self, key: *const GUID, value: *const PROPVARIANT) -> Result<()> {
        unsafe { self.store.SetItem(key, value) }
    }
    fn DeleteItem(&self, key: *const GUID) -> Result<()> {
        unsafe { self.store.DeleteItem(key) }
    }
    fn DeleteAllItems(&self) -> Result<()> {
        unsafe { self.store.DeleteAllItems() }
    }
    fn SetUINT32(&self, key: *const GUID, value: u32) -> Result<()> {
        unsafe { self.store.SetUINT32(key, value) }
    }
    fn SetUINT64(&self, key: *const GUID, value: u64) -> Result<()> {
        unsafe { self.store.SetUINT64(key, value) }
    }
    fn SetDouble(&self, key: *const GUID, value: f64) -> Result<()> {
        unsafe { self.store.SetDouble(key, value) }
    }
    fn SetGUID(&self, key: *const GUID, value: *const GUID) -> Result<()> {
        unsafe { self.store.SetGUID(key, value) }
    }
    fn SetString(&self, key: *const GUID, value: &PCWSTR) -> Result<()> {
        unsafe { self.store.SetString(key, *value) }
    }
    fn SetBlob(&self, key: *const GUID, value: *const u8, size: u32) -> Result<()> {
        raw!(self.SetBlob(key, value, size))
    }
    fn SetUnknown(&self, key: *const GUID, value: Ref<IUnknown>) -> Result<()> {
        unsafe { self.store.SetUnknown(key, value.as_ref()) }
    }
    fn LockStore(&self) -> Result<()> {
        unsafe { self.store.LockStore() }
    }
    fn UnlockStore(&self) -> Result<()> {
        unsafe { self.store.UnlockStore() }
    }
    fn GetCount(&self) -> Result<u32> {
        unsafe { self.store.GetCount() }
    }
    fn GetItemByIndex(&self, index: u32, key: *mut GUID, value: *mut PROPVARIANT) -> Result<()> {
        raw!(self.GetItemByIndex(index, key, value))
    }
    fn CopyAllItems(&self, target: Ref<IMFAttributes>) -> Result<()> {
        unsafe { self.store.CopyAllItems(target.as_ref()) }
    }
}
