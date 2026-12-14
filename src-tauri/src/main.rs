// Чтобы в релизной сборке не открывалось окно консоли, а журнал шёл в файл.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    heards_lib::run()
}
