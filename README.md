# Sloppy

Sloppy — процедурный язык программирования для ИИ-агентов. Компилятор
проверяет типы, эффекты, контракты, владение ресурсами и обработку ошибок.

```sloppy
import std.io;

fn main() -> uint8 effects(io, panic) {
    io.println("Hello, world!");
    return 0;
}
```

Для `io.println` нужны два эффекта. Функция пишет в стандартный вывод (`io`)
и может вызвать панику при ошибке записи (`panic`).

## Быстрый старт

Нужны стабильный Rust с Cargo и системный компоновщик. Для программ
с `std.io`, `std.fs` или `std.lines` также нужны компилятор C11 (`cc`)
и заголовки POSIX.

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
