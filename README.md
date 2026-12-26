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

Sloppy генерирует LLVM IR и собирает программы через Clang.
Для сборки нужны Clang, заголовки POSIX и компилятор C11.
Для `std.http` нужен `/usr/bin/curl`.

Для первой сборки из истории Astik понадобятся `./astik` и [Sloppy v0.18.0](https://github.com/XaveScor/sloppy/releases/tag/v0.18.0).
Команда `SLOPPY_STAGE0=/path/to/sloppy-0.18.0 ./bootstrap/adt.sh` соберёт
промежуточный компилятор с поддержкой ADT и установит его в `bootstrap/sloppy`.

Из корня репозитория выполните

```sh
./bootstrap/llvm.sh
./target/llvm/sloppy check examples/bytes.sloppy
./target/llvm/sloppy run examples/bytes.sloppy -- Ada
./target/llvm/sloppy test examples/bytes.sloppy
```

Программа выведет `Hello, Ada!`. Команда `test` найдёт тесты в соседнем
файле [bytes.test.sloppy](examples/bytes.test.sloppy).

Для сборки оптимизированного компилятора с проверкой воспроизводимости
выполните `./bootstrap/llvm.sh --verify`.

Sloppy автоматически запускает демон проекта для повторного использования
результатов проверки. `--cache-stats` показывает статистику, `--no-daemon`
оставляет только дисковый кэш, `--no-cache` отключает оба. Для остановки
демона выполните `sloppy daemon stop`. Список команд доступен через `sloppy --help`.

## Примеры

- [Контракты функций](examples/contracts.sloppy)
- [Поиск по файлам с помощью srg](examples/srg.md)
- [Стандартная библиотека и её тесты](std/)
