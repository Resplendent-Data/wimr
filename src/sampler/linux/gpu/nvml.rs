//! Optional NVIDIA Management Library. Keep one driver handle on the sampling
//! thread rather than launching nvidia-smi every second.
use crate::model::System;
use std::ffi::{c_int, c_void};

type Handle = *mut c_void;
type Init = unsafe extern "C" fn() -> c_int;
type GetDevice = unsafe extern "C" fn(u32, *mut Handle) -> c_int;
type Utilization = unsafe extern "C" fn(Handle, *mut Usage) -> c_int;
type MemoryInfo = unsafe extern "C" fn(Handle, *mut Memory) -> c_int;

#[repr(C)]
#[derive(Default)]
struct Usage {
    gpu: u32,
    memory: u32,
}

// nvmlMemory_t (original, unversioned nvmlDeviceGetMemoryInfo).
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

struct Library(Handle);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            libc::dlclose(self.0);
        }
    }
}

pub struct Device {
    _lib: Library,
    handle: Handle,
    shutdown: Init,
    utilization: Utilization,
    memory: MemoryInfo,
}

impl Device {
    pub fn open() -> Option<Self> {
        if !std::path::Path::new("/dev/nvidiactl").exists() {
            return None;
        }
        // The symbol signatures below follow nvml.h. Resolve everything before
        // initialization; the library outlives every function pointer.
        unsafe {
            let raw = libc::dlopen(
                c"libnvidia-ml.so.1".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            );
            if raw.is_null() {
                return None;
            }
            let lib = Library(raw);
            macro_rules! symbol {
                ($name:expr, $ty:ty) => {{
                    let ptr = libc::dlsym(raw, $name.as_ptr());
                    if ptr.is_null() {
                        return None;
                    }
                    std::mem::transmute::<Handle, $ty>(ptr)
                }};
            }
            let init = symbol!(c"nvmlInit_v2", Init);
            let shutdown = symbol!(c"nvmlShutdown", Init);
            let device = symbol!(c"nvmlDeviceGetHandleByIndex_v2", GetDevice);
            let utilization = symbol!(c"nvmlDeviceGetUtilizationRates", Utilization);
            let memory = symbol!(c"nvmlDeviceGetMemoryInfo", MemoryInfo);
            if init() != 0 {
                return None;
            }
            let mut handle = std::ptr::null_mut();
            if device(0, &mut handle) != 0 || handle.is_null() {
                shutdown();
                return None;
            }
            Some(Self {
                _lib: lib,
                handle,
                shutdown,
                utilization,
                memory,
            })
        }
    }

    pub fn sample(&self, system: &mut System) {
        let mut usage = Usage::default();
        let mut memory = Memory::default();
        system.details.gpu_source = Some("NVIDIA");
        if unsafe { (self.utilization)(self.handle, &mut usage) } == 0 && usage.gpu <= 100 {
            system.usage.gpu = Some(usage.gpu as f32);
        }
        if unsafe { (self.memory)(self.handle, &mut memory) } == 0 {
            system.details.vram_total = Some(memory.total as f32 / 1_048_576.);
            system.details.vram_used = Some(memory.used as f32 / 1_048_576.);
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}
