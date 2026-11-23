//! The subset of libmpv's stable client and software render ABIs used by one decoder.
use anyhow::{Context, Result, bail};
use libloading::Library;
use std::ffi::{CStr, c_char, c_double, c_int, c_void};

pub(super) type Handle = *mut c_void;
pub(super) type Wake = unsafe extern "C" fn(*mut c_void);

#[repr(C)]
pub(super) struct Event {
    pub kind: c_int,
    pub error: c_int,
    pub token: u64,
    pub data: Handle,
}

#[repr(C)]
pub(super) struct Property {
    pub name: *const c_char,
    pub format: c_int,
    pub data: Handle,
}

#[repr(C)]
pub(super) struct EndFile {
    pub reason: c_int,
    pub error: c_int,
}

#[repr(C)]
pub(super) struct Param(pub c_int, pub Handle);
impl Param {
    pub const END: Self = Self(0, std::ptr::null_mut());
}

macro_rules! bindings {
    ($( $field:ident = $symbol:ident ( $( $arg:ty ),* ) -> $ret:ty ),+ $(,)?) => {
        pub(super) struct Api {
            $(pub $field: unsafe extern "C" fn($($arg),*) -> $ret,)+
            _library: Library,
        }
        impl Api {
            pub fn load() -> Result<Self> {
                let library = library().context("缺少 libmpv 2 媒体播放库")?;
                // Every pointer is kept together with the library that owns it.
                unsafe {
                    Ok(Self {
                        $($field: *library.get(concat!(stringify!($symbol), "\0").as_bytes())?,)+
                        _library: library,
                    })
                }
            }
        }
    }
}

bindings! {
    version = mpv_client_api_version() -> std::ffi::c_ulong,
    create = mpv_create() -> Handle,
    initialize = mpv_initialize(Handle) -> c_int,
    destroy = mpv_terminate_destroy(Handle) -> (),
    error = mpv_error_string(c_int) -> *const c_char,
    option = mpv_set_option_string(Handle, *const c_char, *const c_char) -> c_int,
    command = mpv_command_async(Handle, u64, *const *const c_char) -> c_int,
    observe = mpv_observe_property(Handle, u64, *const c_char, c_int) -> c_int,
    wait = mpv_wait_event(Handle, c_double) -> *const Event,
    wakeup = mpv_set_wakeup_callback(Handle, Option<Wake>, Handle) -> (),
    render_create = mpv_render_context_create(*mut Handle, Handle, *mut Param) -> c_int,
    render_free = mpv_render_context_free(Handle) -> (),
    render_wakeup = mpv_render_context_set_update_callback(Handle, Option<Wake>, Handle) -> (),
    render_update = mpv_render_context_update(Handle) -> u64,
    render = mpv_render_context_render(Handle, *mut Param) -> c_int,
}

impl Api {
    pub fn check(&self, code: c_int) -> Result<()> {
        if code < 0 {
            let text = unsafe { CStr::from_ptr((self.error)(code)) };
            bail!("{}", text.to_string_lossy());
        }
        Ok(())
    }
}

fn library() -> Result<Library> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, Library as Dll};
        for name in ["libmpv-2.dll", "mpv-2.dll"] {
            if let Ok(dll) = unsafe { Dll::load_with_flags(name, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) }
            {
                return Ok(dll.into());
            }
        }
        bail!("请将 libmpv-2.dll 安装在 FastVibe 可执行文件旁");
    }
    #[cfg(not(windows))]
    {
        let name = if cfg!(target_os = "macos") {
            "libmpv.2.dylib"
        } else {
            "libmpv.so.2"
        };
        Ok(unsafe { Library::new(name) }?)
    }
}
