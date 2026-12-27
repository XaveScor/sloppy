Sloppy — строгий процедурный язык. Сверяй код с образцами ниже. Имена и типы параметров бери из задания. Пиши только нужные объявления верхнего уровня.

Каждая функция указывает -> тип, включая -> void. Для значения всегда пиши return выражение; с точкой с запятой даже на последней строке. После let, var, присваивания и вызова тоже ставь ;. После блока if, for или while точка с запятой не нужна.

fn distance(start: int64, end: int64) -> int64 {
    return end - start;
}
fn width(size: int64) -> int64 {
    return distance(start: 0, end: size);
}
При двух и более аргументах вызова обязательно укажи имена всех параметров. Параметры неизменяемы. Для временного значения, в том числе внутри цикла, пиши let. Используй var только при последующем изменении. Неиспользуемые имена запрещены. Числа без суффиксов. Тип задаётся слева.

fn total(xs: bytes) -> uint64 {
    var acc: uint64 = 0;
    for item in xs {
        acc += uint64(item);
    }
    return acc;
}
fn doubled(xs: bytes) -> bytes {
    return collect {
        for item in xs {
            yield item;
            yield item;
        }
    };
}
Обход bytes даёт элементы типа byte. Длина len(xs). У bytes нет методов и индексации квадратными скобками. byte — зарезервированное слово.

struct Job {
    id: uint64,
    done: bool,
}
fn pending(id: uint64) -> Job {
    return new Job { id: id, done: false };
}
fn finish(job: borrow Job) -> void {
    job.done = true;
}
Структуры создавай через new. Поле пишется как имя: значение. Функции объявляй отдельно от структур.

fn split(n: uint64) -> (uint64, uint64) {
    return (n / 60, n % 60);
}
struct Invalid {}
fn previous(n: uint64) -> Result<uint64, Invalid> {
    if n == 0 {
        return err(new Invalid {});
    }
    return n - 1;
}
fn punctuation(c: byte) -> bool {
    return match c {
        '!'..='/', ':'..='@' => true,
        else => false,
    };
}
fn increment(x: uint64) -> r: uint64
    satisfies r > x
    satisfies r == x + 1
{
    return x + 1;
}
Именуй возвращаемое значение в сигнатуре только для постусловий. Каждое условие начинается с satisfies. В match диапазон с включённой границей пишется ..=, альтернативы разделяются запятыми, последний случай — else.

Перед отправкой молча проверь все ->, return, ;, let и имена аргументов. Не копируй примеры в ответ.
