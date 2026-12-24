/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The name that the Compositor knows a GPU by: Gfx::GpuDeviceIdentity.

use std::ffi::{CStr, c_char, c_void};
use std::mem::transmute;
use std::ptr::{null, null_mut};

type Function = unsafe extern "C" fn();
type GetInstanceProcAddr = unsafe extern "C" fn(*mut c_void, *const c_char) -> Option<Function>;
type CreateInstance = unsafe extern "C" fn(*const InstanceCreateInfo, *const c_void, *mut *mut c_void) -> i32;
type DestroyInstance = unsafe extern "C" fn(*mut c_void, *const c_void);
type EnumeratePhysicalDevices = unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32;
type GetPhysicalDeviceProperties2 = unsafe extern "C" fn(*mut c_void, *mut PhysicalDeviceProperties2);

#[repr(C)]
struct ApplicationInfo {
    structure_type: u32,
    next: *const c_void,
    application_name: *const c_char,
    application_version: u32,
    engine_name: *const c_char,
    engine_version: u32,
    api_version: u32,
}

#[repr(C)]
struct InstanceCreateInfo {
    structure_type: u32,
    next: *const c_void,
    flags: u32,
    application_info: *const ApplicationInfo,
    enabled_layer_count: u32,
    enabled_layer_names: *const *const c_char,
    enabled_extension_count: u32,
    enabled_extension_names: *const *const c_char,
}

#[repr(C)]
struct PhysicalDeviceProperties2 {
    structure_type: u32,
    next: *mut c_void,
    /// More room than the 824 bytes of VkPhysicalDeviceProperties, which nothing here reads.
    properties: [u64; 128],
}

#[repr(C)]
struct PhysicalDeviceIdProperties {
    structure_type: u32,
    next: *mut c_void,
    device_uuid: [u8; 16],
    driver_uuid: [u8; 16],
    device_luid: [u8; 8],
    device_node_mask: u32,
    device_luid_valid: u32,
}

#[repr(C)]
struct PhysicalDeviceDrmProperties {
    structure_type: u32,
    next: *mut c_void,
    has_primary: u32,
    has_render: u32,
    primary_major: i64,
    primary_minor: i64,
    render_major: i64,
    render_minor: i64,
}

const APPLICATION_INFO: u32 = 0;
const INSTANCE_CREATE_INFO: u32 = 1;
const PHYSICAL_DEVICE_PROPERTIES_2: u32 = 1_000_059_001;
const PHYSICAL_DEVICE_ID_PROPERTIES: u32 = 1_000_071_004;
const PHYSICAL_DEVICE_DRM_PROPERTIES: u32 = 1_000_353_000;
const API_VERSION_1_1: u32 = (1 << 22) | (1 << 12);

/// The UUIDs of the device and the driver that Vulkan has for the GPU with this render node, as
/// Gfx::gpu_device_identity_of() puts them together.
pub fn identity_of(render_node: (u32, u32)) -> Option<Vec<u8>> {
    // SAFETY: The types above are those of the Vulkan headers, the names are of functions with these signatures, and
    //         what each call is lent outlives it. The library stays loaded.
    unsafe {
        let library = libc::dlopen(c"libvulkan.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if library.is_null() {
            return None;
        }
        let symbol = libc::dlsym(library, c"vkGetInstanceProcAddr".as_ptr());
        if symbol.is_null() {
            return None;
        }
        let get_instance_proc_addr = transmute::<*mut c_void, GetInstanceProcAddr>(symbol);
        let load = |instance, name: &CStr| get_instance_proc_addr(instance, name.as_ptr());

        let create_instance = transmute::<Function, CreateInstance>(load(null_mut(), c"vkCreateInstance")?);
        let application_info = ApplicationInfo {
            structure_type: APPLICATION_INFO,
            next: null(),
            application_name: null(),
            application_version: 0,
            engine_name: null(),
            engine_version: 0,
            api_version: API_VERSION_1_1,
        };
        let create_info = InstanceCreateInfo {
            structure_type: INSTANCE_CREATE_INFO,
            next: null(),
            flags: 0,
            application_info: &raw const application_info,
            enabled_layer_count: 0,
            enabled_layer_names: null(),
            enabled_extension_count: 0,
            enabled_extension_names: null(),
        };
        let mut instance = null_mut();
        if create_instance(&raw const create_info, null(), &raw mut instance) != 0 {
            return None;
        }

        let destroy_instance = transmute::<Function, DestroyInstance>(load(instance, c"vkDestroyInstance")?);
        let enumerate_devices =
            transmute::<Function, EnumeratePhysicalDevices>(load(instance, c"vkEnumeratePhysicalDevices")?);
        let get_properties =
            transmute::<Function, GetPhysicalDeviceProperties2>(load(instance, c"vkGetPhysicalDeviceProperties2")?);

        let mut count = 0;
        enumerate_devices(instance, &raw mut count, null_mut());
        let mut devices = vec![null_mut(); count as usize];
        if enumerate_devices(instance, &raw mut count, devices.as_mut_ptr()) < 0 {
            count = 0;
        }
        devices.truncate(count as usize);

        let identity = devices.into_iter().find_map(|device| {
            let mut drm = PhysicalDeviceDrmProperties {
                structure_type: PHYSICAL_DEVICE_DRM_PROPERTIES,
                next: null_mut(),
                has_primary: 0,
                has_render: 0,
                primary_major: 0,
                primary_minor: 0,
                render_major: 0,
                render_minor: 0,
            };
            let mut ids = PhysicalDeviceIdProperties {
                structure_type: PHYSICAL_DEVICE_ID_PROPERTIES,
                next: (&raw mut drm).cast(),
                device_uuid: [0; 16],
                driver_uuid: [0; 16],
                device_luid: [0; 8],
                device_node_mask: 0,
                device_luid_valid: 0,
            };
            let mut properties = PhysicalDeviceProperties2 {
                structure_type: PHYSICAL_DEVICE_PROPERTIES_2,
                next: (&raw mut ids).cast(),
                properties: [0; 128],
            };
            get_properties(device, &raw mut properties);
            // NB: A driver that does not know the DRM properties leaves them alone, and so has no render node.
            let is_device = drm.has_render != 0
                && drm.render_major == i64::from(render_node.0)
                && drm.render_minor == i64::from(render_node.1);
            is_device.then(|| [ids.device_uuid, ids.driver_uuid].concat())
        });
        destroy_instance(instance, null());
        identity
    }
}
