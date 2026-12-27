; Runtime for Sloppy programs on 64-bit hosts.
; A slice holds its own data pointer and the base of its allocation. Null
; base means static/borrowed bytes. Only the base can be retained or freed.
%seq = type {ptr, i64, ptr}
%fixed = type { ptr, i64, i64 }
; References, initialized elements, stride, element visitor, capacity, padding.
%storage = type {i64, i64, i64, ptr, i64, i64}
%binding = type {ptr, ptr, ptr}
@sl.roots = internal global ptr null
@sl.pending = internal global ptr null
@sl.depth = internal global i64 0
@sl.capacity = internal global i64 0
declare ptr @realloc(ptr, i64)
@sl.arguments = internal global %fixed zeroinitializer
@sl.nl = private constant [1 x i8] c"\0A"
@sl.oom.msg = private constant [23 x i8] c"panic: buffer too large"
; The bench driver activates these probes only in the metrics executable.
;bench declare void @sl_bench_event(i64, i64)
declare ptr @malloc(i64)
declare ptr @calloc(i64, i64)
declare void @free(ptr)
declare void @exit(i32) noreturn
declare ptr @signal(i32, ptr)
declare i64 @write(i32, ptr, i64)
declare i64 @strlen(ptr)
declare i32 @memcmp(ptr, ptr, i64)
declare ptr @memchr(ptr, i32, i64)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1 immarg)
declare {i64,i1} @llvm.uadd.with.overflow.i64(i64, i64)
declare {i64,i1} @llvm.umul.with.overflow.i64(i64, i64)

; References held by expressions are released after the enclosing statement.
; Calls save a watermark, including across sequential coroutine suspensions.
; Destruction can enqueue children, so recursive trees need no recursive free.
define internal void @sl.defer(ptr %base) noinline {
entry:
  %static = icmp eq ptr %base, null
  br i1 %static, label %done, label %check
check:
  %depth = load i64, ptr @sl.depth
  %cap = load i64, ptr @sl.capacity
  %full = icmp eq i64 %depth, %cap
  br i1 %full, label %grow, label %push
grow:
  %twice = mul i64 %cap, 2
  %new = add i64 %twice, 64
  %size = mul i64 %new, 8
  %old = load ptr, ptr @sl.pending
;bench   call void @sl_bench_event(i64 4, i64 0)
  %mem = call ptr @realloc(ptr %old, i64 %size)
  %bad = icmp eq ptr %mem, null
  br i1 %bad, label %oom, label %grown
oom:
  call void @exit(i32 101)
  unreachable
grown:
  store ptr %mem, ptr @sl.pending
  store i64 %new, ptr @sl.capacity
  br label %push
push:
  %items = load ptr, ptr @sl.pending
  %slot = getelementptr ptr, ptr %items, i64 %depth
  store ptr %base, ptr %slot
  %next = add i64 %depth, 1
  store i64 %next, ptr @sl.depth
  br label %done
done:
  ret void
}

; 0 defers a release, 1 retains, 2 pins a snapshot for an expression.
; 3 retires a dead binding or child. No expression borrows that reference
; any more, so shared owners need no pending entry. Defer the last owner
; even here to keep destruction iterative for recursive values.
define internal void @sl.ref(ptr %base, i8 %mode) {
  %static = icmp eq ptr %base, null
  br i1 %static, label %done, label %check
check:
  %h = getelementptr %storage, ptr %base, i64 -1
  switch i8 %mode, label %keep [ i8 0, label %later i8 3, label %retire ]
retire:
  %owners = load i64, ptr %h
  %last = icmp eq i64 %owners, 1
  br i1 %last, label %later, label %shared
shared:
  %remaining = sub i64 %owners, 1
  store i64 %remaining, ptr %h
  br label %done
keep:
  %refs = load i64, ptr %h
  %next = add i64 %refs, 1
  store i64 %next, ptr %h
  %pin = icmp eq i8 %mode, 2
  br i1 %pin, label %later, label %done
later:
  call void @sl.defer(ptr %base)
  br label %done
done:
  ret void
}

define internal void @sl.seq.ref(ptr %slot, i8 %mode) {
  %at = getelementptr %seq, ptr %slot, i32 0, i32 2
  %base = load ptr, ptr %at
  call void @sl.ref(ptr %base, i8 %mode)
  ret void
}

define internal void @sl.box.ref(ptr %slot, i8 %mode) {
  %base = load ptr, ptr %slot
  call void @sl.ref(ptr %base, i8 %mode)
  ret void
}

define internal void @sl.visit(ptr %base, i64 %start, i8 %mode) noinline {
entry:
  %h = getelementptr %storage, ptr %base, i64 -1
  %field = getelementptr %storage, ptr %h, i32 0, i32 3
  %visit = load ptr, ptr %field
  %plain = icmp eq ptr %visit, null
  br i1 %plain, label %done, label %init
init:
  %count = getelementptr %storage, ptr %h, i32 0, i32 1
  %n = load i64, ptr %count
  %size = getelementptr %storage, ptr %h, i32 0, i32 2
  %stride = load i64, ptr %size
  br label %loop
loop:
  %i = phi i64 [%start, %init], [%next, %body]
  %more = icmp ult i64 %i, %n
  br i1 %more, label %body, label %done
body:
  %off = mul i64 %i, %stride
  %p = getelementptr i8, ptr %base, i64 %off
  call void %visit(ptr %p, i8 %mode)
  %next = add i64 %i, 1
  br label %loop
done:
  ret void
}

; Expose the empty-stack test at each call site so LLVM can fold it
; when no operation has changed the depth since the mark.
define internal void @sl.drain(i64 %mark) alwaysinline {
  %n = load i64, ptr @sl.depth
  %end = icmp eq i64 %n, %mark
  br i1 %end, label %done, label %slow
slow:
  call void @sl.drain.slow(i64 %mark)
  br label %done
done:
  ret void
}

define internal void @sl.drain.slow(i64 %mark) noinline {
  br label %pop
pop:
  %n = load i64, ptr @sl.depth
  %i = sub i64 %n, 1
  store i64 %i, ptr @sl.depth
  %items = load ptr, ptr @sl.pending
  %slot = getelementptr ptr, ptr %items, i64 %i
  %base = load ptr, ptr %slot
  %h = getelementptr %storage, ptr %base, i64 -1
  %refs = load i64, ptr %h
  %left = sub i64 %refs, 1
  store i64 %left, ptr %h
  %last = icmp eq i64 %left, 0
  br i1 %last, label %destroy, label %loop
destroy:
  call void @sl.visit(ptr %base, i64 0, i8 3)
  call void @free(ptr %h)
  br label %loop
loop:
  ; Destruction may itself have deferred the last references to children.
  %now = load i64, ptr @sl.depth
  %end = icmp eq i64 %now, %mark
  br i1 %end, label %done, label %pop
done:
  ret void
}

; Local slots are stack-allocated in the function or coroutine frame.
define internal void @sl.bind(ptr %binding, ptr %address, ptr %visit) {
  call void %visit(ptr %address, i8 1)
  %prev = load ptr, ptr @sl.roots
  %slot = getelementptr %binding, ptr %binding, i32 0, i32 1
  %fn = getelementptr %binding, ptr %binding, i32 0, i32 2
  store ptr %prev, ptr %binding
  store ptr %address, ptr %slot
  store ptr %visit, ptr %fn
  store ptr %binding, ptr @sl.roots
  ret void
}

define internal void @sl.pop(ptr %mark) alwaysinline {
  %node = load ptr, ptr @sl.roots
  %end = icmp eq ptr %node, %mark
  br i1 %end, label %done, label %slow
slow:
  call void @sl.pop.slow(ptr %mark)
  br label %done
done:
  ret void
}

define internal void @sl.pop.slow(ptr %mark) noinline {
  br label %release
release:
  %node = load ptr, ptr @sl.roots
  %prev = load ptr, ptr %node
  store ptr %prev, ptr @sl.roots
  %slot = getelementptr %binding, ptr %node, i32 0, i32 1
  %fn = getelementptr %binding, ptr %node, i32 0, i32 2
  %address = load ptr, ptr %slot
  %visit = load ptr, ptr %fn
  %retired = icmp eq ptr %visit, null
  br i1 %retired, label %loop, label %active
active:
  call void %visit(ptr %address, i8 3)
  br label %loop
loop:
  %now = load ptr, ptr @sl.roots
  %end = icmp eq ptr %now, %mark
  br i1 %end, label %done, label %release
done:
  ret void
}

; Private buffers and temporary C copies are not shared until publication.
; Only initialized storage is zeroed. A reserve starts with no live elements.
define internal ptr @sl.reserve(i64 %count, i64 %size, i1 %zero) {
  %product = call {i64,i1} @llvm.umul.with.overflow.i64(i64 %count, i64 %size)
  %bytes = extractvalue {i64,i1} %product, 0
  %overflow = extractvalue {i64,i1} %product, 1
  %large = icmp ugt i64 %bytes, 9223372036854775758
  %failed = or i1 %overflow, %large
  br i1 %failed, label %bad, label %allocate
allocate:
  %total = add i64 %bytes, 49
;bench   call void @sl_bench_event(i64 0, i64 %total)
  br i1 %zero, label %initialized, label %empty
initialized:
  %cleared = call ptr @calloc(i64 1, i64 %total)
  br label %check
empty:
  %raw = call ptr @malloc(i64 %total)
  br label %check
check:
  %head = phi ptr [%cleared, %initialized], [%raw, %empty]
  %null = icmp eq ptr %head, null
  br i1 %null, label %bad, label %done
done:
  %n = getelementptr %storage, ptr %head, i32 0, i32 1
  %stride = getelementptr %storage, ptr %head, i32 0, i32 2
  %cap = getelementptr %storage, ptr %head, i32 0, i32 4
  %live = select i1 %zero, i64 %count, i64 0
  store i64 %live, ptr %n
  store i64 %size, ptr %stride
  store i64 %count, ptr %cap
  %data = getelementptr %storage, ptr %head, i64 1
  ret ptr %data
bad:
  call void @sl.oom()
  unreachable
}

define internal void @sl.init.owner(ptr %data, ptr %visit) {
  %head = getelementptr %storage, ptr %data, i64 -1
  %field = getelementptr %storage, ptr %head, i32 0, i32 3
  store ptr %visit, ptr %field
  store i64 1, ptr %head
  ret void
}

define internal void @sl.publish(ptr %data, ptr %visit) {
  call void @sl.init.owner(ptr %data, ptr %visit)
  call void @sl.defer(ptr %data)
  ret void
}

define internal void @sl.discard(ptr %data) {
  %head = getelementptr %storage, ptr %data, i64 -1
  call void @free(ptr %head)
  ret void
}

define internal ptr @sl.alloc(i64 %count, i64 %size, ptr %visit) {
  %data = call ptr @sl.reserve(i64 %count, i64 %size, i1 true)
  call void @sl.publish(ptr %data, ptr %visit)
  ret ptr %data
}

; A resource with a destructor is one pointer to a stable, aligned
; payload preceded by this header. The list is ordered by ownership
; transfer, not allocation. A Result edge unwinds to the stamp saved
; before accepting owned parameters, leaving callers' loans intact.
%owner = type {ptr, ptr, ptr, i64, ptr, ptr}
@sl.dropping = internal global i1 false
@sl.head = internal global ptr null
@sl.stamp = internal global i64 0

define internal void @sl.link(ptr %p) {
  %old = load ptr, ptr @sl.head
  %back = getelementptr %owner, ptr %p, i32 0, i32 1
  store ptr @sl.head, ptr %back
  store ptr %old, ptr %p
  store ptr %p, ptr @sl.head
  %last = load i64, ptr @sl.stamp
  %next = add i64 %last, 1
  store i64 %next, ptr @sl.stamp
  %stamp = getelementptr %owner, ptr %p, i32 0, i32 3
  store i64 %next, ptr %stamp
  %empty = icmp eq ptr %old, null
  br i1 %empty, label %done, label %fix
fix:
  %prev = getelementptr %owner, ptr %old, i32 0, i32 1
  store ptr %p, ptr %prev
  br label %done
done:
  ret void
}

; The back link points to the slot containing p, possibly @sl.head.
define internal void @sl.unlink(ptr %p) {
  %back = getelementptr %owner, ptr %p, i32 0, i32 1
  %prev = load ptr, ptr %back
  %next = load ptr, ptr %p
  store ptr %next, ptr %prev
  %last = icmp eq ptr %next, null
  br i1 %last, label %done, label %fix
fix:
  %link = getelementptr %owner, ptr %next, i32 0, i32 1
  store ptr %prev, ptr %link
  br label %done
done:
  ret void
}

define internal ptr @sl.own(i64 %size, ptr %drop, ptr %visit) {
  %space = add i64 %size, ptrtoint (ptr getelementptr (%owner, ptr null, i64 1) to i64)
;bench   call void @sl_bench_event(i64 0, i64 %space)
  %p = call ptr @calloc(i64 1, i64 %space)
  %failed = icmp eq ptr %p, null
  br i1 %failed, label %bad, label %done
bad:
  call void @sl.oom()
  unreachable
done:
  %fn = getelementptr %owner, ptr %p, i32 0, i32 2
  store ptr %drop, ptr %fn
  %field = getelementptr %owner, ptr %p, i32 0, i32 4
  store ptr %visit, ptr %field
  %scope = getelementptr %owner, ptr %p, i32 0, i32 5
  store ptr null, ptr %scope
  call void @sl.link(ptr %p)
  ret ptr %p
}

define internal void @sl.move(ptr %p) {
  call void @sl.unlink(ptr %p)
  call void @sl.link(ptr %p)
  ret void
}

; A block token survives moves to and from nested blocks. Relinking the
; leaves before the parent makes the list itself the destruction order.
define internal void @sl.adopt(ptr %p, ptr %region) {
  %scope = getelementptr %owner, ptr %p, i32 0, i32 5
  store ptr %region, ptr %scope
  call void @sl.move(ptr %p)
  ret void
}

define internal void @sl.leave(ptr %region) {
entry:
  br label %restart
restart:
  %first = load ptr, ptr @sl.head
  br label %loop
loop:
  %p = phi ptr [ %first, %restart ], [ %next, %skip ]
  %end = icmp eq ptr %p, null
  br i1 %end, label %done, label %test
test:
  %scope = getelementptr %owner, ptr %p, i32 0, i32 5
  %owner = load ptr, ptr %scope
  %match = icmp eq ptr %owner, %region
  br i1 %match, label %drop, label %skip
skip:
  %next = load ptr, ptr %p
  br label %loop
drop:
  call void @sl.release(ptr %p)
  br label %restart
done:
  ret void
}

define internal void @sl.release(ptr %p) {
  call void @sl.unlink(ptr %p)
  %fn = getelementptr %owner, ptr %p, i32 0, i32 2
  %cleanup = load ptr, ptr %fn
  %ref = alloca ptr
  store ptr %p, ptr %ref
  %before = load i1, ptr @sl.dropping
  store i1 true, ptr @sl.dropping
  call i8 %cleanup(ptr %ref)
  store i1 %before, ptr @sl.dropping
  call void @sl.free.owner(ptr %p)
  ret void
}

; A full destructure transfers all fields and suppresses the outer hook.
define internal void @sl.forget(ptr %p) {
  call void @sl.unlink(ptr %p)
  call void @sl.free.owner(ptr %p)
  ret void
}

define internal void @sl.free.owner(ptr %p) {
  %field = getelementptr %owner, ptr %p, i32 0, i32 4
  %visit = load ptr, ptr %field
  %plain = icmp eq ptr %visit, null
  br i1 %plain, label %done, label %children
children:
  %slot = getelementptr %owner, ptr %p, i64 1
  call void %visit(ptr %slot, i8 0)
  br label %done
done:
  call void @free(ptr %p)
  ret void
}

; A Buffer owns its data exclusively. Reallocation changes the data pointer
; but never the owner stamp, even when a callee grows a borrowed buffer.
define internal ptr @sl.buffer(i64 %n) {
  %data = call ptr @sl.reserve(i64 %n, i64 1, i1 true)
  %p = call ptr @sl.own(i64 ptrtoint (ptr getelementptr (%seq, ptr null, i64 1) to i64), ptr @sl.drop.buffer, ptr null)
  %slot = getelementptr %owner, ptr %p, i64 1
  %s = insertvalue %seq zeroinitializer, ptr %data, 0
  %pair = insertvalue %seq %s, i64 %n, 1
  %buf = insertvalue %seq %pair, ptr %data, 2
  store %seq %buf, ptr %slot
  ret ptr %p
}

define internal i8 @sl.drop.buffer(ptr %ref) {
  %p = load ptr, ptr %ref
  %slot = getelementptr %owner, ptr %p, i64 1
  %data = load ptr, ptr %slot
  call void @sl.discard(ptr %data)
  ret i8 0
}

; Transfer the allocation without copying the bytes or running the destructor.
define internal %seq @sl.freeze(ptr %p) {
  %slot = getelementptr %owner, ptr %p, i64 1
  %buf = load %seq, ptr %slot
  %data = extractvalue %seq %buf, 0
  call void @sl.publish(ptr %data, ptr null)
  call void @sl.unlink(ptr %p)
  call void @free(ptr %p)
  ret %seq %buf
}

define internal void @sl.unwind(i64 %mark) {
  br label %loop
loop:
  %p = load ptr, ptr @sl.head
  %end = icmp eq ptr %p, null
  br i1 %end, label %done, label %check
check:
  %at = getelementptr %owner, ptr %p, i32 0, i32 3
  %stamp = load i64, ptr %at
  %owned = icmp ugt i64 %stamp, %mark
  br i1 %owned, label %release, label %done
release:
  call void @sl.release(ptr %p)
  br label %loop
done:
  ret void
}

define internal void @sl.clear() {
entry:
  call void @sl.unwind(i64 0)
  call void @sl.pop(ptr null)
  call void @sl.drain(i64 0)
  %mem = load ptr, ptr @sl.pending
  call void @free(ptr %mem)
  ret void
}

define internal void @sl.write.line(i32 %fd, %seq %msg) {
  %c = extractvalue %seq %msg, 0
  %d = extractvalue %seq %msg, 1
  call i64 @write(i32 %fd, ptr %c, i64 %d)
  call i64 @write(i32 %fd, ptr @sl.nl, i64 1)
  ret void
}

define internal void @sl.fail(%seq %site, %seq %msg) noreturn {
  %a = extractvalue %seq %site, 0
  %b = extractvalue %seq %site, 1
  call i64 @write(i32 2, ptr %a, i64 %b)
  call void @sl.write.line(i32 2, %seq %msg)
  %active = load i1, ptr @sl.dropping
  br i1 %active, label %stop, label %cleanup
cleanup:
  call void @sl.clear()
  br label %stop
stop:
  call void @exit(i32 101)
  unreachable
}

define internal void @sl.oom() noreturn {
  call void @sl.fail(%seq {ptr @sl.oom.msg, i64 23, ptr null}, %seq zeroinitializer)
  unreachable
}

define internal %seq @sl.bytes.copy(%seq %a) {
  %copy = call %seq @sl.bytes.duplicate(%seq %a)
  %data = extractvalue %seq %copy, 0
  call void @sl.publish(ptr %data, ptr null)
  ret %seq %copy
}

define internal %seq @sl.bytes.duplicate(%seq %a) {
  %p = extractvalue %seq %a, 0
  %m = extractvalue %seq %a, 1
  %dst = call ptr @sl.reserve(i64 %m, i64 1, i1 true)
;bench   call void @sl_bench_event(i64 1, i64 %m)
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %p, i64 %m, i1 false)
  %s = insertvalue %seq zeroinitializer, ptr %dst, 0
  %pair = insertvalue %seq %s, i64 %m, 1
  %result = insertvalue %seq %pair, ptr %dst, 2
  ret %seq %result
}

; Keep the allocation and prefix copy out of each inlined append site.
define internal ptr @sl.bytes.grow(ptr %p, i64 %m, i64 %len, i1 %exclusive) noinline {
;bench   call void @sl_bench_event(i64 3, i64 0)
  %space = mul i64 %len, 2
  %fresh = call ptr @sl.reserve(i64 %space, i64 1, i1 false)
;bench   call void @sl_bench_event(i64 1, i64 %m)
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %p, i64 %m, i1 false)
  br i1 %exclusive, label %replace, label %share
replace:
  call void @sl.discard(ptr %p)
  ret ptr %fresh
share:
  call void @sl.publish(ptr %fresh, ptr null)
  ret ptr %fresh
}

; Bytes may share a prefix. Extend only the most recent view in place.
define internal %seq @sl.bytes.extend(%seq %a, %seq %b, i1 %exclusive) {
  %p = extractvalue %seq %a, 0
  %m = extractvalue %seq %a, 1
  %base = extractvalue %seq %a, 2
  %q = extractvalue %seq %b, 0
  %n = extractvalue %seq %b, 1
  %empty = icmp eq i64 %n, 0
  br i1 %empty, label %same, label %count
same:
  ret %seq %a
count:
  %sum = call {i64,i1} @llvm.uadd.with.overflow.i64(i64 %m, i64 %n)
  %overflow = extractvalue {i64,i1} %sum, 1
  %len = extractvalue {i64,i1} %sum, 0
  %huge = icmp ugt i64 %len, 9223372036854775807
  %badsize = or i1 %overflow, %huge
  br i1 %badsize, label %bad, label %check
bad:
  call void @sl.oom()
  unreachable
check:
  %managed = icmp ne ptr %base, null
  %whole = icmp eq ptr %base, %p
  %candidate = and i1 %managed, %whole
  br i1 %candidate, label %snapshot, label %grow
snapshot:
  %h = getelementptr %storage, ptr %base, i64 -1
  %size = getelementptr %storage, ptr %h, i32 0, i32 1
  %space_at = getelementptr %storage, ptr %h, i32 0, i32 4
  %used = load i64, ptr %size
  %cap = load i64, ptr %space_at
  %fits = icmp ule i64 %len, %cap
  %latest = icmp eq i64 %m, %used
  %room = and i1 %fits, %latest
  br i1 %room, label %append, label %grow
grow:
  %fresh = call ptr @sl.bytes.grow(ptr %p, i64 %m, i64 %len, i1 %exclusive)
  br label %append
append:
  %dst = phi ptr [%p, %snapshot], [%fresh, %grow]
  %last = getelementptr %storage, ptr %dst, i64 -1, i32 1
  store i64 %len, ptr %last
  %tail = getelementptr i8, ptr %dst, i64 %m
;bench   call void @sl_bench_event(i64 1, i64 %n)
  call void @llvm.memcpy.p0.p0.i64(ptr %tail, ptr %q, i64 %n, i1 false)
  %s = insertvalue %seq zeroinitializer, ptr %dst, 0
  %pair = insertvalue %seq %s, i64 %len, 1
  %result = insertvalue %seq %pair, ptr %dst, 2
  ret %seq %result
}

define internal i1 @sl.equal(%seq %a, %seq %b) {
  %m = extractvalue %seq %a, 1
  %n = extractvalue %seq %b, 1
  %same = icmp eq i64 %m, %n
  br i1 %same, label %compare, label %no
no:
  ret i1 false
compare:
  %p = extractvalue %seq %a, 0
  %q = extractvalue %seq %b, 0
  %cmp = call i32 @memcmp(ptr %p, ptr %q, i64 %m)
  %eq = icmp eq i32 %cmp, 0
  ret i1 %eq
}

define internal i64 @sl.find(%seq %a, i8 %needle, i64 %start) {
  %p = extractvalue %seq %a, 0
  %n = extractvalue %seq %a, 1
  %tail = getelementptr i8, ptr %p, i64 %start
  %remaining = sub i64 %n, %start
  %c = zext i8 %needle to i32
  %found = call ptr @memchr(ptr %tail, i32 %c, i64 %remaining)
  %missing = icmp eq ptr %found, null
  %end = ptrtoint ptr %found to i64
  %base = ptrtoint ptr %p to i64
  %offset = sub i64 %end, %base
  %index = select i1 %missing, i64 -1, i64 %offset
  ret i64 %index
}

define internal %seq @sl.lower(%seq %a) {
entry:
  %s = call %seq @sl.bytes.copy(%seq %a)
  %p = extractvalue %seq %s, 0
  %n = extractvalue %seq %s, 1
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %more = icmp ult i64 %i, %n
  br i1 %more, label %body, label %done
body:
  %at = getelementptr i8, ptr %p, i64 %i
  %c = load i8, ptr %at
  %r = sub i8 %c, 65
  %upper = icmp ult i8 %r, 26
  %lower = add i8 %c, 32
  %out = select i1 %upper, i8 %lower, i8 %c
  store i8 %out, ptr %at
  %next = add i64 %i, 1
  br label %loop
done:
  ret %seq %s
}

define internal %seq @sl.text(i128 %value, i1 %signed) {
entry:
  %buf = call ptr @sl.alloc(i64 40, i64 1, ptr null)
  %high = icmp slt i128 %value, 0
  %neg = and i1 %signed, %high
  %inv = sub i128 0, %value
  %mag = select i1 %neg, i128 %inv, i128 %value
  br label %loop
loop:
  %v = phi i128 [%mag, %entry], [%q, %loop]
  %pos = phi i64 [40, %entry], [%offset, %loop]
  %offset = sub i64 %pos, 1
  %q = udiv i128 %v, 10
  %r = urem i128 %v, 10
  %digit = trunc i128 %r to i8
  %c = add i8 %digit, 48
  %at = getelementptr i8, ptr %buf, i64 %offset
  store i8 %c, ptr %at
  %more = icmp ne i128 %q, 0
  br i1 %more, label %loop, label %done
done:
  %prev = sub i64 %offset, 1
  %sign = getelementptr i8, ptr %buf, i64 %prev
  store i8 45, ptr %sign
  %start = select i1 %neg, i64 %prev, i64 %offset
  %data = getelementptr i8, ptr %buf, i64 %start
  %length = sub i64 40, %start
  %s = insertvalue %seq zeroinitializer, ptr %data, 0
  %pair = insertvalue %seq %s, i64 %length, 1
  %out = insertvalue %seq %pair, ptr %buf, 2
  ret %seq %out
}

define internal void @sl.init(i32 %argc, ptr %argv) {
entry:
  ; Ignore SIGPIPE so a closed pipe returns EPIPE to std.io and std.net.
  ; SIGPIPE = 13 and SIG_IGN = (void *)1 on Darwin and Linux.
  call ptr @signal(i32 13, ptr inttoptr (i64 1 to ptr))
  %positive = icmp sgt i32 %argc, 0
  %count = sub i32 %argc, 1
  %size = select i1 %positive, i32 %count, i32 0
  %n = zext i32 %size to i64
  %data = call ptr @sl.alloc(i64 %n, i64 ptrtoint (ptr getelementptr (%seq, ptr null, i64 1) to i64), ptr @sl.seq.ref)
  %s = insertvalue %fixed zeroinitializer, ptr %data, 0
  %out = insertvalue %fixed %s, i64 %n, 1
  %args = insertvalue %fixed %out, i64 %n, 2
  store %fixed %args, ptr @sl.arguments
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %more = icmp ult i64 %i, %n
  br i1 %more, label %body, label %done
body:
  %next = add i64 %i, 1
  %slot = getelementptr ptr, ptr %argv, i64 %next
  %p = load ptr, ptr %slot
  %length = call i64 @strlen(ptr %p)
  %a = insertvalue %seq zeroinitializer, ptr %p, 0
  %b = insertvalue %seq %a, i64 %length, 1
  %at = getelementptr %seq, ptr %data, i64 %i
  store %seq %b, ptr %at
  br label %loop
done:
  ret void
}

; The first continuation byte has tighter bounds for E0, ED, F0 and F4.
define internal i1 @sl.utf8(%seq %s) {
entry:
  %p = extractvalue %seq %s, 0
  %n = extractvalue %seq %s, 1
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %advance]
  %left = phi i8 [0, %entry], [%pending, %advance]
  %low = phi i8 [0, %entry], [%min, %advance]
  %high = phi i8 [0, %entry], [%max, %advance]
  %done = icmp eq i64 %i, %n
  %start = icmp eq i8 %left, 0
  br i1 %done, label %end, label %read
read:
  %at = getelementptr i8, ptr %p, i64 %i
  %c = load i8, ptr %at
  br i1 %start, label %lead, label %tail
tail:
  %ge = icmp uge i8 %c, %low
  %le = icmp ule i8 %c, %high
  %valid = and i1 %ge, %le
  %less = sub i8 %left, 1
  br i1 %valid, label %advance, label %bad
lead:
  %ascii = icmp ult i8 %c, 128
  %delta = sub i8 %c, 194
  %legal = icmp ule i8 %delta, 50
  %ok = or i1 %ascii, %legal
  %two = icmp ult i8 %c, 224
  %three = icmp ult i8 %c, 240
  %wide = select i1 %three, i8 2, i8 3
  %need = select i1 %two, i8 1, i8 %wide
  %count = select i1 %ascii, i8 0, i8 %need
  %e0 = icmp eq i8 %c, 224
  %ed = icmp eq i8 %c, 237
  %f0 = icmp eq i8 %c, 240
  %f4 = icmp eq i8 %c, 244
  %l = select i1 %e0, i8 160, i8 128
  %h = select i1 %ed, i8 159, i8 191
  %lo = select i1 %f0, i8 144, i8 %l
  %hi = select i1 %f4, i8 143, i8 %h
  br i1 %ok, label %advance, label %bad
advance:
  %pending = phi i8 [%less, %tail], [%count, %lead]
  %min = phi i8 [128, %tail], [%lo, %lead]
  %max = phi i8 [191, %tail], [%hi, %lead]
  %next = add i64 %i, 1
  br label %loop
end:
  ret i1 %start
bad:
  ret i1 false
}

; An InternalArray owns a complete allocation. The initialized prefix is
; mirrored in the refcount header so cleanup never visits the spare tail.
define internal %fixed @sl.fixed.owned(i64 %cap, i64 %stride, ptr %visit) {
  %empty = icmp eq i64 %cap, 0
  br i1 %empty, label %none, label %check
none:
  ret %fixed zeroinitializer
check:
  %data = call ptr @sl.reserve(i64 %cap, i64 %stride, i1 false)
  call void @sl.init.owner(ptr %data, ptr %visit)
  %out = insertvalue %fixed zeroinitializer, ptr %data, 0
  %result = insertvalue %fixed %out, i64 %cap, 2
  ret %fixed %result
}

; Expression results belong to the pending stack until bound or discarded.
define internal void @sl.fixed.temporary(%fixed %f) {
  %data = extractvalue %fixed %f, 0
  %empty = icmp eq ptr %data, null
  br i1 %empty, label %done, label %track
track:
  call void @sl.defer(ptr %data)
  br label %done
done:
  ret void
}

define internal %fixed @sl.fixed.new(i64 %cap, i64 %stride, ptr %visit) {
  %f = call %fixed @sl.fixed.owned(i64 %cap, i64 %stride, ptr %visit)
  call void @sl.fixed.temporary(%fixed %f)
  ret %fixed %f
}

define internal void @sl.fixed.length(ptr %slot, i64 %len) {
  %size = getelementptr %fixed, ptr %slot, i32 0, i32 1
  store i64 %len, ptr %size
  %data = load ptr, ptr %slot
  %used = getelementptr %storage, ptr %data, i64 -1, i32 1
  store i64 %len, ptr %used
  ret void
}

; Only called for a non-empty allocation. Preserve capacity on COW.
define internal ptr @sl.fixed.unique(ptr %slot) {
  %array = load %fixed, ptr %slot
  %data = extractvalue %fixed %array, 0
  %head = getelementptr %storage, ptr %data, i64 -1
  %owners = load i64, ptr %head
  %single = icmp eq i64 %owners, 1
  br i1 %single, label %keep, label %copy
keep:
  ret ptr %data
copy:
  %cap = extractvalue %fixed %array, 2
  %len = extractvalue %fixed %array, 1
  %at = getelementptr %storage, ptr %head, i32 0, i32 2
  %stride = load i64, ptr %at
  %visitor = getelementptr %storage, ptr %head, i32 0, i32 3
  %visit = load ptr, ptr %visitor
  %new = call %fixed @sl.fixed.new(i64 %cap, i64 %stride, ptr %visit)
  %fresh = extractvalue %fixed %new, 0
  %bytes = mul i64 %len, %stride
;bench   call void @sl_bench_event(i64 1, i64 %bytes)
;bench   call void @sl_bench_event(i64 2, i64 0)
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %data, i64 %bytes, i1 false)
  store ptr %fresh, ptr %slot
  call void @sl.fixed.length(ptr %slot, i64 %len)
  call void @sl.visit(ptr %fresh, i64 0, i8 1)
  call void @sl.ref(ptr %fresh, i8 1)
  call void @sl.defer(ptr %data)
  ret ptr %fresh
}

; The two loans are disjoint. typing.array_builtin proves the destination
; is empty and its capacity covers the entire initialized source prefix.
define internal void @sl.fixed.transfer(ptr %source, ptr %target, i64 %stride) {
  %src = load %fixed, ptr %source
  %n = extractvalue %fixed %src, 1
  %empty = icmp eq i64 %n, 0
  br i1 %empty, label %done, label %check
check:
  %old = extractvalue %fixed %src, 0
  %head = getelementptr %storage, ptr %old, i64 -1
  %owners = load i64, ptr %head
  %single = icmp eq i64 %owners, 1
  br i1 %single, label %move, label %copy
move:
  %p = call ptr @sl.fixed.unique(ptr %source)
  %q = call ptr @sl.fixed.unique(ptr %target)
  %bytes = mul i64 %n, %stride
;bench   call void @sl_bench_event(i64 1, i64 %bytes)
  call void @llvm.memcpy.p0.p0.i64(ptr %q, ptr %p, i64 %bytes, i1 false)
  call void @sl.fixed.length(ptr %source, i64 0)
  call void @sl.fixed.length(ptr %target, i64 %n)
  br label %done
copy:
  ; A snapshot must retain the original initialized prefix. Give source a
  ; fresh empty allocation of the same capacity and copy directly into the
  ; destination, rather than first copying the prefix to source and moving it
  ; again. Destination now owns additional references to managed elements.
  %dest = call ptr @sl.fixed.unique(ptr %target)
  %capacity = extractvalue %fixed %src, 2
  %field = getelementptr %storage, ptr %head, i32 0, i32 3
  %visit = load ptr, ptr %field
  %replacement = call %fixed @sl.fixed.new(i64 %capacity, i64 %stride, ptr %visit)
  %fresh = extractvalue %fixed %replacement, 0
  call void @sl.ref(ptr %fresh, i8 1)
  store %fixed %replacement, ptr %source
  %copied = mul i64 %n, %stride
;bench   call void @sl_bench_event(i64 1, i64 %copied)
  call void @llvm.memcpy.p0.p0.i64(ptr %dest, ptr %old, i64 %copied, i1 false)
  call void @sl.fixed.length(ptr %target, i64 %n)
  call void @sl.visit(ptr %dest, i64 0, i8 1)
  ; Keep the source's old reference until both the byte copy and all child
  ; retains are complete, even when target previously shared this storage.
  call void @sl.defer(ptr %old)
  br label %done
done:
  ret void
}

; Byte buffers retain the C-compatible view representation. Mutating a
; view first materializes it into private, contiguous storage.
define internal i64 @sl.bytes.capacity(%seq %a) {
  %base = extractvalue %seq %a, 2
  %data = extractvalue %seq %a, 0
  %n = extractvalue %seq %a, 1
  %managed = icmp ne ptr %base, null
  %whole = icmp eq ptr %base, %data
  %ok = and i1 %managed, %whole
  br i1 %ok, label %full, label %view
full:
  %at = getelementptr %storage, ptr %base, i64 -1, i32 4
  %cap = load i64, ptr %at
  ret i64 %cap
view:
  ret i64 %n
}

define internal %seq @sl.bytes.view(%fixed %f) {
  %data = extractvalue %fixed %f, 0
  %n = extractvalue %fixed %f, 1
  %v = insertvalue %seq zeroinitializer, ptr %data, 0
  %w = insertvalue %seq %v, i64 %n, 1
  %r = insertvalue %seq %w, ptr %data, 2
  ret %seq %r
}

define internal %fixed @sl.fixed.copy.owned(ptr %p, i64 %n, i64 %cap, i64 %stride, ptr %visit) {
  %f = call %fixed @sl.fixed.owned(i64 %cap, i64 %stride, ptr %visit)
  %empty = icmp eq i64 %n, 0
  br i1 %empty, label %done, label %copy
copy:
  %data = extractvalue %fixed %f, 0
  %bytes = mul i64 %n, %stride
;bench   call void @sl_bench_event(i64 1, i64 %bytes)
  call void @llvm.memcpy.p0.p0.i64(ptr %data, ptr %p, i64 %bytes, i1 false)
  %used = getelementptr %storage, ptr %data, i64 -1, i32 1
  store i64 %n, ptr %used
  call void @sl.visit(ptr %data, i64 0, i8 1)
  br label %done
done:
  %out = insertvalue %fixed %f, i64 %n, 1
  ret %fixed %out
}

define internal %fixed @sl.fixed.copy(ptr %p, i64 %n, i64 %cap, i64 %stride, ptr %visit) {
  %f = call %fixed @sl.fixed.copy.owned(ptr %p, i64 %n, i64 %cap, i64 %stride, ptr %visit)
  call void @sl.fixed.temporary(%fixed %f)
  ret %fixed %f
}

define internal void @sl.bytes.prepare(ptr %slot) {
  %s = load %seq, ptr %slot
  %base = extractvalue %seq %s, 2
  %p = extractvalue %seq %s, 0
  %n = extractvalue %seq %s, 1
  %cap = call i64 @sl.bytes.capacity(%seq %s)
  %managed = icmp ne ptr %base, null
  %whole = icmp eq ptr %base, %p
  %ok = and i1 %managed, %whole
  br i1 %ok, label %ready, label %materialize
materialize:
  ; The slot takes the sole reference. A temporary owner would force
  ; fixed.unique to copy these bytes again on the very first write.
  %f = call %fixed @sl.fixed.copy.owned(ptr %p, i64 %n, i64 %cap, i64 1, ptr null)
  call void @sl.ref(ptr %base, i8 0)
  store %fixed %f, ptr %slot
  ret void
ready:
  %at = getelementptr %fixed, ptr %slot, i32 0, i32 2
  store i64 %cap, ptr %at
  ret void
}

define internal void @sl.bytes.finish(ptr %slot) {
  %f = load %fixed, ptr %slot
  %s = call %seq @sl.bytes.view(%fixed %f)
  store %seq %s, ptr %slot
  ret void
}

; Move to a larger block selected by the caller, or detach a snapshot.
define internal ptr @sl.fixed.spare(ptr %slot, i64 %stride, ptr %visit, ptr %policy, i1 %exclusive) {
  %a = load %fixed, ptr %slot
  %n = extractvalue %fixed %a, 1
  %cap = extractvalue %fixed %a, 2
  %fits = icmp ult i64 %n, %cap
  br i1 %fits, label %use, label %check
use:
  br i1 %exclusive, label %direct, label %detach
direct:
  %data = extractvalue %fixed %a, 0
  ret ptr %data
detach:
  %same = call ptr @sl.fixed.unique(ptr %slot)
  ret ptr %same
check:
  %need = add i64 %n, 1
  %next = call i64 %policy(i64 %cap, i64 %need)
  %valid = icmp ult i64 %n, %next
  br i1 %valid, label %grow, label %bad
bad:
  call void @sl.oom()
  unreachable
grow:
  %old = extractvalue %fixed %a, 0
;bench   call void @sl_bench_event(i64 3, i64 0)
  %new = call %fixed @sl.fixed.copy(ptr %old, i64 %n, i64 %next, i64 %stride, ptr %visit)
  %fresh = extractvalue %fixed %new, 0
  call void @sl.ref(ptr %fresh, i8 1)
  call void @sl.ref(ptr %old, i8 0)
  store %fixed %new, ptr %slot
  ret ptr %fresh
}

; A collect sink has a single owner. The root is installed while the slot
; is still empty and follows the current allocation through every growth.
define internal void @sl.collect.init(ptr %slot, i64 %iterations, i64 %width, i64 %stride, ptr %visit, i1 %exact) {
  %product = call {i64,i1} @llvm.umul.with.overflow.i64(i64 %iterations, i64 %width)
  %n = extractvalue {i64,i1} %product, 0
  %overflow = extractvalue {i64,i1} %product, 1
  %failed = and i1 %exact, %overflow
  br i1 %failed, label %bad, label %reserve
bad:
  call void @sl.oom()
  unreachable
reserve:
  ; Limit speculative allocation for sparse filters to 64 KiB.
  %zero = icmp eq i64 %stride, 0
  %unit = select i1 %zero, i64 1, i64 %stride
  %budget = udiv i64 65536, %unit
  %large = icmp ugt i64 %n, %budget
  %cap = select i1 %large, i64 %budget, i64 %n
  %size = select i1 %exact, i64 %n, i64 %cap
  %out = call %fixed @sl.fixed.owned(i64 %size, i64 %stride, ptr %visit)
  store %fixed %out, ptr %slot
  ret void
}

define internal ptr @sl.collect.reserve(ptr %slot, i64 %add, i64 %stride, ptr %visit) {
  %a = load %fixed, ptr %slot
  %old = extractvalue %fixed %a, 0
  %n = extractvalue %fixed %a, 1
  %cap = extractvalue %fixed %a, 2
  %room = sub i64 %cap, %n
  %fits = icmp ule i64 %add, %room
  br i1 %fits, label %use, label %grow
use:
  ret ptr %old
grow:
  %need = add i64 %n, %add
  %wrapped = icmp ult i64 %need, %n
  br i1 %wrapped, label %bad, label %allocate
bad:
  call void @sl.oom()
  unreachable
allocate:
  %small = icmp ult i64 %cap, 8
  %twice = shl i64 %cap, 1
  %target = select i1 %small, i64 8, i64 %twice
  %more = icmp ugt i64 %need, %target
  ; A large spread should leave room for a separator or another small yield.
  %extra = add i64 %need, 8
  %overflow = icmp ult i64 %extra, %need
  %minimum = select i1 %overflow, i64 %need, i64 %extra
  %next = select i1 %more, i64 %minimum, i64 %target
;bench   call void @sl_bench_event(i64 3, i64 0)
  %new = call %fixed @sl.fixed.owned(i64 %next, i64 %stride, ptr %visit)
  %fresh = extractvalue %fixed %new, 0
  %empty = icmp eq ptr %old, null
  br i1 %empty, label %done, label %move
move:
  ; Unlike a user-visible array, a sink cannot have snapshots. Move the
  ; prefix with its references intact, without visiting or dropping them.
  %bytes = mul i64 %n, %stride
;bench   call void @sl_bench_event(i64 1, i64 %bytes)
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %old, i64 %bytes, i1 false)
  call void @sl.discard(ptr %old)
  br label %done
done:
  store %fixed %new, ptr %slot
  call void @sl.fixed.length(ptr %slot, i64 %n)
  ret ptr %fresh
}

define internal void @sl.collect.extend(ptr %slot, ptr %source, i64 %count, i64 %stride, ptr %visit) {
  %empty = icmp eq i64 %count, 0
  br i1 %empty, label %done, label %copy
copy:
  %data = call ptr @sl.collect.reserve(ptr %slot, i64 %count, i64 %stride, ptr %visit)
  %len = getelementptr %fixed, ptr %slot, i32 0, i32 1
  %start = load i64, ptr %len
  %offset = mul i64 %start, %stride
  %dest = getelementptr i8, ptr %data, i64 %offset
  %bytes = mul i64 %count, %stride
;bench   call void @sl_bench_event(i64 1, i64 %bytes)
  call void @llvm.memcpy.p0.p0.i64(ptr %dest, ptr %source, i64 %bytes, i1 false)
  %end = add i64 %start, %count
  call void @sl.fixed.length(ptr %slot, i64 %end)
  call void @sl.visit(ptr %data, i64 %start, i8 1)
  br label %done
done:
  ret void
}
