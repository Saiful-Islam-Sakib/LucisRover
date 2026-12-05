//! Sandboxed WebAssembly host for plugin previews and columns.
//!
//! ABI (no imports; a fresh instance per call):
//! - exports `memory` and `alloc(len: i32) -> i32`;
//! - `preview(name_ptr, name_len, data_ptr, data_len) -> i64` returns `(ptr << 32) | len` of
//!   UTF-8 JSON `{"title":..,"text":..,"mono":bool,"table":[[k,v],..]}`;
//! - `column(id_ptr, id_len, name_ptr, name_len, data_ptr, data_len) -> i64` returns
//!   `(ptr << 32) | len` of a UTF-8 string (length 0 = no value).

use serde::Deserialize;
use wasmi::{Config, Engine, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder};

const FUEL: u64 = 1_000_000_000;
const MEMORY: usize = 256 * 1024 * 1024;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;

/// What a preview call returns.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PreviewOut {
    pub title: String,
    pub text: String,
    pub mono: bool,
    pub table: Vec<(String, String)>,
}

/// A compiled module; cheap to clone and safe to share between threads.
#[derive(Clone)]
pub struct WasmModule {
    engine: Engine,
    module: Module,
}

impl std::fmt::Debug for WasmModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WasmModule")
    }
}

impl WasmModule {
    pub fn new(bytes: &[u8]) -> Result<Self, String> {
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, bytes).map_err(|e| e.to_string())?;
        if module.imports().len() > 0 {
            return Err("the module imports functions; plugins may not import anything".into());
        }
        Ok(Self { engine, module })
    }

    pub fn exports(&self, name: &str) -> bool {
        self.module.exports().any(|e| e.name() == name)
    }

    pub fn preview(&self, name: &str, data: &[u8]) -> Result<PreviewOut, String> {
        let out = self.call("preview", &[name.as_bytes(), data])?;
        serde_json::from_slice(&out).map_err(|e| format!("preview returned bad JSON: {e}"))
    }

    pub fn column(&self, id: &str, name: &str, data: &[u8]) -> Result<String, String> {
        let out = self.call("column", &[id.as_bytes(), name.as_bytes(), data])?;
        let mut s = String::from_utf8_lossy(&out).into_owned();
        if let Some(i) = s.find(['\r', '\n']) {
            s.truncate(i);
        }
        Ok(s)
    }

    fn call(&self, func: &str, inputs: &[&[u8]]) -> Result<Vec<u8>, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY)
            .instances(1)
            .build();
        let mut store: Store<StoreLimits> = Store::new(&self.engine, limits);
        store.limiter(|l| l);
        store.set_fuel(FUEL).map_err(|e| e.to_string())?;
        let linker = Linker::<StoreLimits>::new(&self.engine);
        let inst = linker
            .instantiate_and_start(&mut store, &self.module)
            .map_err(|e| e.to_string())?;
        let memory: Memory = inst
            .get_memory(&store, "memory")
            .ok_or("the module has no exported `memory`")?;
        let alloc = inst
            .get_typed_func::<i32, i32>(&store, "alloc")
            .map_err(|e| format!("alloc: {e}"))?;
        let mut args = Vec::with_capacity(inputs.len() * 2);
        for input in inputs {
            let len = i32::try_from(input.len()).map_err(|_| "input too large")?;
            let ptr = alloc.call(&mut store, len).map_err(trap)?;
            memory
                .write(&mut store, ptr as u32 as usize, input)
                .map_err(|e| format!("alloc returned a bad pointer: {e}"))?;
            args.push(wasmi::Val::I32(ptr));
            args.push(wasmi::Val::I32(len));
        }
        let f = inst
            .get_func(&store, func)
            .ok_or_else(|| format!("the module doesn't export `{func}`"))?;
        let mut result = [wasmi::Val::I64(0)];
        f.call(&mut store, &args, &mut result).map_err(trap)?;
        let wasmi::Val::I64(packed) = result[0] else {
            return Err(format!("`{func}` must return i64"));
        };
        let ptr = (packed as u64 >> 32) as usize;
        let len = (packed as u64 & 0xFFFF_FFFF) as usize;
        if len > MAX_OUTPUT {
            return Err("output too large".into());
        }
        let mut out = vec![0; len];
        memory
            .read(&store, ptr, &mut out)
            .map_err(|e| format!("bad output pointer: {e}"))?;
        Ok(out)
    }
}

fn trap(e: wasmi::Error) -> String {
    let s = e.to_string();
    if s.contains("fuel") {
        "the plugin ran too long and was stopped".into()
    } else {
        format!("the plugin failed: {s}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A bump allocator; `column` echoes the file data, `preview` returns fixed JSON,
    // `spin` loops forever.
    const WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (global $top (mut i32) (i32.const 1024))
  (data (i32.const 16) "{\"title\":\"T\",\"text\":\"hi\",\"table\":[[\"k\",\"v\"]]}")
  (func (export "alloc") (param $n i32) (result i32)
    (local $p i32)
    global.get $top
    local.set $p
    global.get $top
    local.get $n
    i32.add
    global.set $top
    local.get $p)
  (func (export "column") (param i32 i32 i32 i32 i32 i32) (result i64)
    local.get 4
    i64.extend_i32_u
    i64.const 32
    i64.shl
    local.get 5
    i64.extend_i32_u
    i64.or)
  (func (export "preview") (param i32 i32 i32 i32) (result i64)
    i64.const 0x100000000
    i64.const 16
    i64.mul
    i64.const 45
    i64.or)
  (func (export "spin") (loop $l br $l)))
"#;

    #[test]
    fn calls_column_and_preview() {
        let m = WasmModule::new(WAT.as_bytes()).unwrap();
        assert!(m.exports("column"));
        assert_eq!(
            m.column("c", "a.png", b"640 x 480\nmore").unwrap(),
            "640 x 480"
        );
        let p = m.preview("a.bin", b"").unwrap();
        assert_eq!(p.title, "T");
        assert_eq!(p.text, "hi");
        assert_eq!(p.table, [("k".to_owned(), "v".to_owned())]);
    }

    #[test]
    fn stops_runaway_code() {
        let m = WasmModule::new(WAT.as_bytes()).unwrap();
        let mut store = Store::new(&m.engine, ());
        store.set_fuel(10_000).unwrap();
        let inst = Linker::<()>::new(&m.engine)
            .instantiate_and_start(&mut store, &m.module)
            .unwrap();
        let spin = inst.get_typed_func::<(), ()>(&store, "spin").unwrap();
        assert!(trap(spin.call(&mut store, ()).unwrap_err()).contains("too long"));
    }

    #[test]
    fn rejects_imports() {
        let wat = r#"(module (import "env" "f" (func)))"#;
        assert!(WasmModule::new(wat.as_bytes()).is_err());
    }
}
