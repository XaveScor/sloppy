# Sloppy

Sloppy — процедурный язык программирования для ИИ-агентов. Компилятор
проверяет типы, контракты, владение ресурсами и обработку исключений.

```sloppy
import std.io;

fn greet() -> void throws io.WriteError {
    try io.println("Hello, world!");
}

fn main() -> uint8 {
    try {
        greet();
        return 0;
    } catch {
        (_: io.WriteError) {
            return 1;
        }
    }
}
```

Исключения — обычные структуры. Чтобы передать ошибку вызывающей функции,
укажите её тип в `throws` и поставьте `try` перед вызовом. В `main` все
исключения нужно обработать.

Асинхронные функции вызываются через `await` внутри `async fn` или `async test`.
Для передачи исключения используйте `try await`. Вызовы выполняются
последовательно в одном потоке.

## Быстрый старт

Нужны стабильный Rust с Cargo и системный компоновщик. Системные модули
стандартной библиотеки требуют компилятор C11 (`cc`) и заголовки POSIX.
Для `std.http` нужен `/usr/bin/curl`.

Для сборки нужен [Sloppy v0.1.0](https://github.com/XaveScor/sloppy/releases/tag/v0.1.0).
На macOS с Apple Silicon один раз выполните `./bootstrap/fetch`. На других платформах
укажите в `SLOPPY_BOOTSTRAP` путь к исполняемому файлу этой версии для вашей системы.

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
