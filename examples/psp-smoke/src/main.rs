#![no_std]
#![no_main]

psp::module!("rustcraft_smoke", 1, 0);

fn psp_main() {
    psp::callback::setup_exit_callback().unwrap();
    psp::dprintln!("RustCraft PSP SDK smoke test");
}
