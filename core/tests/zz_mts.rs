use spelpojk::Engine;
#[test]
fn mts_all() {
  let root = std::env::var("MTS").unwrap_or("/tmp/mts/mts-20240926-1737-443f6e1/acceptance".into()); let root = root.as_str();
  let mut files = vec![];
  fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) { for e in std::fs::read_dir(d).unwrap() { let p = e.unwrap().path(); if p.is_dir() { walk(&p, out) } else if p.extension().is_some_and(|x| x == "gb") { out.push(p) } } }
  walk(std::path::Path::new(root), &mut files);
  files.sort();
  let mut pass = 0;
  for f in &files {
    let rom: &'static [u8] = Box::leak(std::fs::read(f).unwrap().into_boxed_slice());
    let name = f.strip_prefix(root).unwrap().display().to_string();
    let Ok(mut emu) = Engine::try_new(rom) else { println!("RES {name} invalid"); continue };
    let mut res = "timeout";
    for _ in 0..400 { emu.tick_cycles(100_000); let _ = emu.take_serial();
      if emu.debug_magic_breakpoints() > 0 { let r = emu.cpu_regs(); res = if (r.b(), r.c(), r.d(), r.e(), r.h(), r.l()) == (3,5,8,13,21,34) { pass += 1; "pass" } else { "FAIL" }; break; } }
    println!("RES {name} {res}");
  }
  println!("RES total {pass}/{}", files.len());
}
