# Sloppy

Sloppy — процедурный язык программирования для ИИ-агентов. Компилятор
проверяет типы, контракты, владение ресурсами и обработку ошибок.

```sloppy
import std.io;

fn greet() -> Result<void, io.WriteError> {
    try io.println("Hello, world!");
}

fn main() -> uint8 {
    try greet() match {
        (_: io.WriteError) => return 1,
    };
    return 0;
}
```

Функция с результатом `Result<T, E>` возвращает значение через `return value`
или ошибку через `return err(error)`. Вызов `try f()` передаёт необработанные
ошибки выше. В `main` все ошибки нужно обработать.

`let (a, b) = (try f(), try g());` останавливается на первой ошибке.
Групповой `try (f(), g()) match { ... }` выполняет оба вызова по порядку.
Обработчик разбирает кортеж статусов `Success` и ошибок.

Асинхронные функции вызываются через `await` внутри `async fn` или `async test`.
Для передачи ошибки используйте `try await`. Вызовы выполняются
последовательно в одном потоке.

## Быстрый старт

По умолчанию Sloppy генерирует LLVM IR и собирает программы через Clang.
Для сборки нужны Clang, заголовки POSIX и компилятор C11.
Для `std.http` нужен `/usr/bin/curl`.

Для первой сборки нужен [Sloppy v0.11.0](https://github.com/XaveScor/sloppy/releases/tag/v0.11.0).
Сохраните компилятор в `bootstrap/sloppy` и выполните `chmod +x bootstrap/sloppy`
или укажите путь к исполняемому файлу в `SLOPPY_STAGE0`.

Для локальной сборки без Rust запустите из корня репозитория

```sh
./bootstrap/llvm.sh
./target/llvm/sloppy check examples/bytes.sloppy
./target/llvm/sloppy run examples/bytes.sloppy -- Ada
./target/llvm/sloppy test examples/bytes.sloppy
```

Программа выведет `Hello, Ada!`. Команда `test` найдёт тесты в соседнем
файле [bytes.test.sloppy](examples/bytes.test.sloppy).

Локальная версия работает без кэша. Для демона, сессий, кэша и бэкенда Rust
соберите `./target/release/sloppy` командой `cargo build --offline --release`
со стабильным Rust. Список команд доступен через `sloppy --help`.

## Примеры

- [Контракты функций](examples/contracts.sloppy)
- [Поиск по файлам с помощью srg](examples/srg.md)
- [Стандартная библиотека и её тесты](std/)
