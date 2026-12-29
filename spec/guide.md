Ты пишешь на строгом процедурном языке Sloppy. Имена и типы бери из задания. Выведи только исходный код. Следуй примерам синтаксиса ниже.

Функции
fn distance(start: int64, end: int64) -> int64 {
    return end - start;
}
Каждая функция указывает -> тип, включая void. Всегда пиши return выражение; с точкой с запятой. При 2+ аргументах вызова обязательны имена параметров. distance(start:x,end:y) или distance(.start,.end). Параметры неизменяемы. let для временных, var только при изменении. Все имена используй.
const BLOCK: uint64 = 512;
Числа десятичные без суффиксов. Приводи к общему типу до вычисления, например int32(x)+int32(y). Избегай переполнения. Логика && || !. Составные присваивания только += и -=. Умножение в цикле пиши полностью: acc = acc * factor; Оператора *= нет.
Кортеж return (a,b);
Распаковка let (a,b)=pair; по одному уровню.

Циклы и match
fn total(xs: bytes) -> uint64 {
    var acc: uint64 = 0;
    for b in xs { acc += uint64(b); }
    return acc.Copy.copy();
}
for i,b in xs даёт индекс uint64 и элемент byte. Для знакового индекса int64(i). В for i in 0..n верх исключён, в 1..=n включён. Если индекс не нужен, используй var k=n; while k>0 { k-=1; }. После блока if, while или for нет ;. if — инструкция. Для выбора значения используй return match или if с return в теле. Возможны break; continue;
fn symbol(c: byte) -> bool {
    return match c {
        'A'..='Z', 'a'..='z', '_' => true,
        else => false,
    };
}
Один байт всегда в одинарных кавычках без префикса: 'a', ' ', ':', '\n'. Префикс b разрешён только перед двойными кавычками. Для bool перечисли true и false. Альтернативы через запятую.

Массивы и строки
Копия значения s.Copy.copy(). "abc" это str, b"abc" это bytes. Есть + и ==. bytes(s) даёт bytes, text(n) даёт str, len(xs) даёт uint64. Встроены slice(data:s,start:i,end:j), contains_byte(data:s,needle:c), find_byte(data:s,needle:c,start:0) -> int64 (-1 при промахе). Границы среза 0<=i<=j<=len(s).
fn decode(s:bytes)->str {
    return try utf8(s) match { (_:Utf8Error)=>return "?", };
}
fn doubled(xs:bytes)->bytes {
    return collect {
        for b in xs { yield b.Copy.copy(); yield b.Copy.copy(); }
    };
}
yield ..xs; добавляет все элементы. Синтаксиса xs[i] нет. Без импорта перебирай байты циклом:
fn first_tab(s:bytes)->int64 {
    for i,c in s { if c=='\t' { return int64(i); } }
    return -1;
}
Для параметра s:borrow bytes замена всего значения — обычное присваивание s=b"abc";
Если дан import internal.array, обязательно используй его. Конструктор array.of(x,y) без параметров типа. Срез array.section(xs,start:i,end:j). Удаление array.take_last(borrow xs) возвращает последний элемент непустого массива.
fn read(xs:bytes,i:uint64)->byte {
    if i>=len(xs) { return 0; }
    return array.at(xs,i).Copy.copy();
}
fn change(xs:borrow bytes,i:uint64,c:byte)->void {
    if i<len(xs) { array.at(xs,i)=c.Copy.copy(); }
}
Изменяемая копия var out=xs.Copy.copy(); Границы обязательны даже для индекса 0.

Типы и контракты
type Id = uint64;
fn wrap(n:uint64)->Id { return Id(n); }
fn raw(id:Id)->uint64 { return uint64(id); }
Номинальный тип требует преобразования в обе стороны.
type Small = x:int64 satisfies x<7;
if n satisfies Small { return n.Copy.copy(); }
Сужение без ; после else:
let i:uint64 satisfies i<len(xs) = pos else { return 0; }
return array.at(xs,i).Copy.copy();
pure fn nonempty(x:bytes)->bool { return len(x)>0; }
fn head(x:bytes)->byte satisfies nonempty(x) { return array.at(x,0).Copy.copy(); }
fn inc(n:int64)->r:int64 satisfies n<100 satisfies r>n { return n+1; }
Для нескольких результатов имена указывай внутри скобок сразу после стрелки. У пары нет общего имени.
fn split(n:uint64)->(q:uint64,r:uint64) satisfies r<10 { return (n/10,n%10); } В контракте borrow новое значение p'.x, старое p.x.

Структуры и владение
#[derive(Copy)]
struct Entry<T> { item:T, }
Атрибут derive ставь непосредственно перед struct, без type и знака равенства.
struct Job { id:uint64, done:bool, }
fn pending(id:uint64)->Job { return new Job { id:id.Copy.copy(), done:false }; }
Чтение параметра x по умолчанию неизменяемое. Для передачи владения объяви x:move T и используй move x. Для копирования значения используй x.Copy.copy(). Деструктуризация let Box{item}=move b; сборка return new Box<T>{item:move item};
fn put(dst:borrow Buffer,s:bytes)->void {
    buffer_append(output:borrow dst,data:s);
}
return freeze(move buf); даёт bytes. Для bytes достаточно let saved=s.Copy.copy(); s=b""; Явное повторное заимствование f(borrow x.field). Нельзя читать x в других аргументах того же вызова.
fn run<T,f:fn(move T)->bool>(x:move T)->bool { return f(move x); }
Вызывай run<T,check>(move x). Для T:Copy используй x.Copy.copy() при возврате значения.

Интерфейсы
interface Get { fn get(self:Self)->byte; }
struct Key {
    private id:byte,
    impl Get { fn get(self:Self)->byte { return self.id.Copy.copy(); } }
}
fn read_key<T:Get>(x:T)->byte { return x.Get.get(); }
Вызовы Key.Init.make(2), (borrow x).Edit.set(), для копируемого x.Get.get(). Метка impl Copy {}. Деструктор impl Drop с fn drop(self:borrow Self)->void внутри struct.

Варианты и ошибки
type State = | .Off | .On(byte);
fn level(s:State)->byte { return match s { .Off=>0, .On(v)=>v.Copy.copy(), }; }
if let .On(v)=s { return v.Copy.copy(); }
let .On(v)=s else { return 0; }
Вариант создаётся как .On(7). В шаблоне ровно одно имя на всё содержимое. Для кортежа сначала свяжи его целиком:
type Vector = | .XY((int64,int64)) | .Zero;
fn sum(v:Vector)->int64 {
    if let .XY(coords)=v {
        let (x,y)=coords;
        return x+y;
    }
    return 0;
}
В match используй .XY(coords)=>{ let (x,y)=coords; return x+y; },
type Mixed = | str | uint64;
Создание Mixed(uint64:1). Разбор return match x { (s:str)=>len(s), (n:uint64)=>n, };
struct Bad {}
fn previous(n:uint64)->Result<uint64,Bad> {
    if n==0 { return err(new Bad{}); }
    return n-1;
}
Успех возвращай напрямую, для void через return; Проброс return try previous(n); Перехват return try previous(n) match { (_:Bad)=>return 0, }; Ветви ловят только ошибки и выходят из функции. Для ошибки с полем (e:Fault)=>return e.code,
async fn run_job()->void { await pause(); }
Асинхронный вызов с ошибкой try await f(x).

Модули и привязки
module answer; только для полного модуля. Экспорт pub fn, pub const, pub struct, pub type. Поля без pub. После import std.ascii; вызов ascii.is_space(c).
extern "C" fn transfer(src:bytes,dst:borrow Buffer)->int32;
extern "C" async fn poll()->int32;
В C убери все size_t и суффикс _t. const uint8_t* превращается в bytes, uint8_t* в borrow Buffer. Сохрани имя указателя. (void) значит ().

Тесты
test normal { assert(ok(1)); }
test edit {
    var doc = new Document { pages: 0 };
    append_page(borrow doc);
    assert(doc.pages == 1);
}
async test waiting { assert(await ready()); }

Реши задачу в конце сообщения. Даже если условие написано как описание функции, реализуй её сейчас. Выведи только исходный код Sloppy. Никакого Markdown, обратных кавычек, пояснений или комментариев. Начни сразу с первого объявления. Не повторяй данный код, не добавляй main и import. Не добавляй тесты к реализации. Если просят проверить готовый код, верни только блок test. Сохрани сигнатуры. Перед ответом проверь: явное return значение; во всех функциях с результатом, ; после каждого выражения и присваивания, var вместо let mut. После последнего объявления сразу закончи ответ.

Задача для реализации на Sloppy
