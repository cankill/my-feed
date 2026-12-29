//! Миграции встраиваются в программу при сборке: без этой строки cargo не заметит новый файл.
fn main() {
    println!("cargo:rerun-if-changed=../../migrations");
}
