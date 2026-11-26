//! Thin wrapper over the Windows HID API: find a device's feature-report
//! collection and exchange feature reports with it. No driver, no C library.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
    HidD_GetHidGuid, HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::core::GUID;

/// An open HID collection.
pub struct Hid {
    handle: HANDLE,
    pub product_id: u16,
}

// The handle is only ever used from the worker thread that owns the `Hid`.
unsafe impl Send for Hid {}

impl Drop for Hid {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.handle) };
    }
}

fn open(path: &[u16]) -> Option<HANDLE> {
    // Access 0 is enough for feature reports, and it works even on mouse
    // collections that Windows itself holds open exclusively.
    let handle = unsafe {
        CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut())
    };
    (handle != INVALID_HANDLE_VALUE && !handle.is_null()).then_some(handle)
}

impl Hid {
    /// Open every present collection of `vendor_id` whose feature report is
    /// `feature_len` bytes. One pass over the system's HID devices finds all
    /// supported devices at once.
    pub fn scan(vendor_id: u16, feature_len: u16) -> Vec<Hid> {
        unsafe {
            let mut guid: GUID = std::mem::zeroed();
            HidD_GetHidGuid(&mut guid);
            let set = SetupDiGetClassDevsW(&guid, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
            if set as isize == -1 || set as isize == 0 {
                return Vec::new();
            }
            let mut found = Vec::new();
            let mut index = 0;
            loop {
                let mut iface: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
                iface.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
                if SetupDiEnumDeviceInterfaces(set, null(), &guid, index, &mut iface) == 0 {
                    break;
                }
                index += 1;

                let mut needed = 0u32;
                SetupDiGetDeviceInterfaceDetailW(set, &iface, null_mut(), 0, &mut needed, null_mut());
                if needed < 8 {
                    continue;
                }
                // SP_DEVICE_INTERFACE_DETAIL_DATA_W: u32 cbSize, then the path.
                let mut buf = vec![0u32; (needed as usize).div_ceil(4)];
                buf[0] = if cfg!(target_pointer_width = "64") { 8 } else { 6 };
                if SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &iface,
                    buf.as_mut_ptr() as *mut _,
                    needed,
                    null_mut(),
                    null_mut(),
                ) == 0
                {
                    continue;
                }
                let chars = (needed as usize - 4) / 2;
                let path = std::slice::from_raw_parts((buf.as_ptr() as *const u8).add(4) as *const u16, chars);

                let Some(handle) = open(path) else { continue };
                // Dropping `hid` closes the handle when it is not one we want.
                let mut hid = Hid { handle, product_id: 0 };
                if let Some(pid) = hid.matches(vendor_id, feature_len) {
                    hid.product_id = pid;
                    found.push(hid);
                }
            }
            SetupDiDestroyDeviceInfoList(set);
            found
        }
    }

    /// Product id if this collection belongs to the vendor and has the
    /// expected feature report size.
    unsafe fn matches(&self, vendor_id: u16, feature_len: u16) -> Option<u16> {
        unsafe {
            let mut attr: HIDD_ATTRIBUTES = std::mem::zeroed();
            attr.Size = size_of::<HIDD_ATTRIBUTES>() as u32;
            if !truthy(HidD_GetAttributes(self.handle, &mut attr)) || attr.VendorID != vendor_id {
                return None;
            }
            let mut preparsed = std::mem::zeroed();
            if !truthy(HidD_GetPreparsedData(self.handle, &mut preparsed)) {
                return None;
            }
            let mut caps: HIDP_CAPS = std::mem::zeroed();
            let status = HidP_GetCaps(preparsed, &mut caps);
            HidD_FreePreparsedData(preparsed);
            (status == HIDP_STATUS_SUCCESS && caps.FeatureReportByteLength == feature_len).then_some(attr.ProductID)
        }
    }
}

/// Something feature reports can be exchanged with: a real HID collection,
/// or a simulated device in tests.
pub trait Port: Send {
    fn product_id(&self) -> u16;
    fn set_feature(&self, report: &[u8]) -> bool;
    fn get_feature(&self, report: &mut [u8]) -> bool;
    /// True when replies are ready at once (a simulation), so nothing waits.
    fn instant(&self) -> bool {
        false
    }
}

impl Port for Hid {
    fn product_id(&self) -> u16 {
        self.product_id
    }

    fn set_feature(&self, report: &[u8]) -> bool {
        unsafe { truthy(HidD_SetFeature(self.handle, report.as_ptr() as *const c_void, report.len() as u32)) }
    }

    fn get_feature(&self, report: &mut [u8]) -> bool {
        unsafe { truthy(HidD_GetFeature(self.handle, report.as_mut_ptr() as *mut c_void, report.len() as u32)) }
    }
}

/// HID calls return a Win32 BOOLEAN, which windows-sys has typed as either
/// `u8` or `bool` depending on the version.
trait Truthy {
    fn truthy(self) -> bool;
}
impl Truthy for bool {
    fn truthy(self) -> bool {
        self
    }
}
impl Truthy for u8 {
    fn truthy(self) -> bool {
        self != 0
    }
}
fn truthy(v: impl Truthy) -> bool {
    v.truthy()
}
