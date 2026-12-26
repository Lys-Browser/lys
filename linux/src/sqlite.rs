//! Minimal reader on the SQLite library of the system. Loaded on first use, so it costs nothing at startup.
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    path::Path,
    ptr::{null, null_mut},
};
const ROW: c_int = 100;
const DONE: c_int = 101;
const OPEN_READWRITE: c_int = 2;

unsafe fn symbol(library: *mut c_void, name: &'static str) -> Option<*mut c_void> {
    let p = unsafe { libc::dlsym(library, name.as_ptr().cast()) };
    (!p.is_null()).then_some(p)
}

macro_rules! api {
    ($($name:ident: fn($($t:ty),*) $(-> $r:ty)?;)*) => {
        #[derive(Clone, Copy)]
        struct Api { $($name: unsafe extern "C" fn($($t),*) $(-> $r)?,)* }
        impl Api {
            fn load() -> Option<Self> {
                unsafe {
                    let m = libc::dlopen(c"libsqlite3.so.0".as_ptr(), libc::RTLD_NOW);
                    if m.is_null() {
                        return None;
                    }
                    Some(Api { $($name: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn($($t),*) $(-> $r)?,
                    >(symbol(m, concat!("sqlite3_", stringify!($name), "\0"))?),)* })
                }
            }
        }
    };
}
api! {
    open_v2: fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
    close: fn(*mut c_void) -> c_int;
    prepare_v2: fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
    bind_text: fn(*mut c_void, c_int, *const c_char, c_int, isize) -> c_int;
    step: fn(*mut c_void) -> c_int;
    finalize: fn(*mut c_void) -> c_int;
    column_int64: fn(*mut c_void, c_int) -> i64;
    column_text: fn(*mut c_void, c_int) -> *const c_char;
    column_blob: fn(*mut c_void, c_int) -> *const u8;
    column_bytes: fn(*mut c_void, c_int) -> c_int;
}

pub struct Db {
    api: Api,
    handle: *mut c_void,
}
impl Db {
    /// Opened for writing because SQLite may have to recover the journal. Only use it on a copy.
    pub fn open(path: &Path) -> Option<Self> {
        let api = Api::load()?;
        let path = CString::new(path.to_str()?).ok()?;
        let mut db = Db { api, handle: null_mut() };
        let code = unsafe { (api.open_v2)(path.as_ptr(), &mut db.handle, OPEN_READWRITE, null()) };
        (code == 0).then_some(db)
    }
    /// Calls `f` for each row. Returns `None` if the query failed.
    pub fn each(&self, sql: &str, argument: Option<&str>, mut f: impl FnMut(&Row)) -> Option<()> {
        let sql = CString::new(sql).ok()?;
        let argument = argument.map(CString::new).transpose().ok()?;
        let mut row = Row { api: self.api, statement: null_mut() };
        unsafe {
            if (self.api.prepare_v2)(self.handle, sql.as_ptr(), -1, &mut row.statement, null_mut()) != 0 {
                return None;
            }
            if let Some(a) = &argument {
                (self.api.bind_text)(row.statement, 1, a.as_ptr(), -1, 0);
            }
            loop {
                match (self.api.step)(row.statement) {
                    ROW => f(&row),
                    DONE => return Some(()),
                    _ => return None,
                }
            }
        }
    }
}
impl Drop for Db {
    fn drop(&mut self) {
        unsafe {
            (self.api.close)(self.handle);
        }
    }
}

pub struct Row {
    api: Api,
    statement: *mut c_void,
}
impl Row {
    pub fn int(&self, i: c_int) -> i64 {
        unsafe { (self.api.column_int64)(self.statement, i) }
    }
    pub fn text(&self, i: c_int) -> String {
        unsafe {
            let p = (self.api.column_text)(self.statement, i);
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        }
    }
    pub fn blob(&self, i: c_int) -> Vec<u8> {
        unsafe {
            let p = (self.api.column_blob)(self.statement, i);
            let n = (self.api.column_bytes)(self.statement, i).max(0) as usize;
            if p.is_null() { vec![] } else { std::slice::from_raw_parts(p, n).to_vec() }
        }
    }
}
impl Drop for Row {
    fn drop(&mut self) {
        unsafe {
            (self.api.finalize)(self.statement);
        }
    }
}
