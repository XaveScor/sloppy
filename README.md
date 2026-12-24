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

Нужны стабильный Rust с Cargo и системный компоновщик. Системные модули
стандартной библиотеки требуют компилятор C11 (`cc`) и заголовки POSIX.
Для `std.http` нужен `/usr/bin/curl`.

Для первой сборки используйте Sloppy `v0.8.0` или
[готовый компилятор v0.9.0 для macOS arm64](https://github.com/XaveScor/sloppy/releases/tag/v0.9.0).
Положите его в `bootstrap/sloppy` или укажите путь к нему в `SLOPPY_STAGE0`.
После скачивания дайте файлу право на запуск командой `chmod +x bootstrap/sloppy`.

Из корня репозитория соберите компилятор и запустите [пример](examples/bytes.sloppy).

```sh
cargo build --offline --release
./target/release/sloppy check examples/bytes.sloppy
./target/release/sloppy run examples/bytes.sloppy -- Ada
./target/release/sloppy test examples/bytes.sloppy
```

Программа выведет `Hello, Ada!`. Команда `test` найдёт тесты в соседнем
файле [bytes.test.sloppy](examples/bytes.test.sloppy).

Чтобы увидеть все команды и параметры, выполните `./target/release/sloppy --help`.

## Примеры

- [Контракты функций](examples/contracts.sloppy)
- [Поиск по файлам с помощью srg](examples/srg.md)
- [Стандартная библиотека и её тесты](std/)
