// Второе имя того же бинаря: установщик кладёт `free.exe` рядом с `fh.exe`.
// Код общий с `fh`: весь `main.rs` подключается модулем, а не копией.

#[path = "main.rs"]
mod inner;

fn main() {
    inner::main();
}
