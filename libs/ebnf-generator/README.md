# EBNF Generator

Генератор на Sloppy принимает две грамматики и пишет три модуля Sloppy в существующий каталог. Из корня репозитория можно запустить пример так.

```sh
mkdir -p target/config
SLOPPY_STD="$PWD/std" bootstrap/sloppy build libs/ebnf-generator/main.sloppy -o target/ebnf-generator
target/ebnf-generator libs/ebnf-generator/tests/config/lexical.ebnf \
    libs/ebnf-generator/tests/config/grammar.ebnf \
    -o target/config --runtime libs/ebnf-generator/runtime
```

По умолчанию шаблоны читаются из `runtime/` относительно текущего каталога.
Библиотечная процедура `generator.generate` принимает содержимое грамматик и обоих шаблонов, возвращает массив `Source` и сообщает об ошибках через `grammar.Error`.

- [Лексическая грамматика](tests/config/lexical.ebnf) задаёт категории в правиле `token` или в правиле из `%entry`. Побеждает самое длинное совпадение, при равной длине важен порядок. `%skip` пропускает категорию, `%reject` отменяет ранее принятый короткий префикс.
- [Синтаксическая грамматика](tests/config/grammar.ebnf) задаёт `%module` и хотя бы одну `%entry`. Разделяйте элементы пробелами. Варианты `|` проверяются по порядку. `?name?` сопоставляет категорию, `'text'` — точное написание. `@x rule` сохраняет результат правила, `{{ = expression }}` возвращает значение. Без типа правило возвращает написание первого токена.
- [Операторы](tests/calc/grammar.ebnf) в `%binary` перечисляются от слабых к сильным. Доступны `left`, `right`, `op`, `at`.
- [Пользовательский терминал](tests/split/grammar.ebnf) при успехе должен продвигать позицию. Его `first` должен покрывать все допустимые начала. Изменения состояния при откате восстанавливает `%checkpoint`.

Импортируйте модуль из `%module`. Процедуры `parse` и `validate` требуют полного разбора и выбрасывают `ParseError`. Если точек входа несколько, к именам добавляется суффикс `_<правило>`. Для собственного потока токенов укажите `%external` и вызывайте `recognize_<правило>` с состоянием PEG.

Автономные тесты из каталога библиотеки запускаются командой
`SLOPPY_STD="$PWD/../../std" ../../bootstrap/sloppy test generator.sloppy`.
