fn main() {
    // libcef.so and the Chromium files sit next to the program
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
}
