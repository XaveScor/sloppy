; Runtime for Sloppy programs on 64-bit hosts.
; Data, element count, and append capacity. Slices and literals have
; capacity zero. For growing arrays the word before data records the
; longest published prefix, shared by every snapshot of that allocation.
%seq = type { ptr, i64, i64 }
@sl.heap = internal global ptr null
@sl.arguments = internal global %seq zeroinitializer
@sl.nl = private constant [1 x i8] c"\0A"
@sl.oom.msg = private constant [23 x i8] c"panic: buffer too large"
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

; A new allocation is private until published. Its owner must either
; publish it once or discard it. Keep 16-byte alignment and a zero guard.
define internal ptr @sl.reserve(i64 %count, i64 %size) {
  %product = call {i64,i1} @llvm.umul.with.overflow.i64(i64 %count, i64 %size)
  %bytes = extractvalue {i64,i1} %product, 0
  %overflow = extractvalue {i64,i1} %product, 1
  %large = icmp ugt i64 %bytes, 9223372036854775790
  %failed = or i1 %overflow, %large
  br i1 %failed, label %bad, label %allocate
allocate:
  %total = add i64 %bytes, 17
  %head = call ptr @calloc(i64 1, i64 %total)
  %null = icmp eq ptr %head, null
  br i1 %null, label %bad, label %done
done:
  %data = getelementptr i8, ptr %head, i64 16
  ret ptr %data
bad:
  call void @sl.oom()
  unreachable
}

; Immutable sequences and their slices may share storage until program exit.
define internal void @sl.publish(ptr %data) {
  %head = getelementptr i8, ptr %data, i64 -16
  %old = load ptr, ptr @sl.heap
  store ptr %old, ptr %head
  store ptr %head, ptr @sl.heap
  ret void
}

define internal void @sl.discard(ptr %data) {
  %head = getelementptr i8, ptr %data, i64 -16
  call void @free(ptr %head)
  ret void
}

define internal ptr @sl.alloc(i64 %count, i64 %size) {
  %data = call ptr @sl.reserve(i64 %count, i64 %size)
  call void @sl.publish(ptr %data)
  ret ptr %data
}

; A resource with a destructor is one pointer to a stable, aligned
; payload preceded by this header. The list is ordered by ownership
; transfer, not allocation. A Result edge unwinds to the stamp saved
; before accepting owned parameters, leaving callers' loans intact.
%owner = type {ptr, ptr, ptr, i64}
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

define internal ptr @sl.own(i64 %size, ptr %drop) {
  %space = add i64 %size, ptrtoint (ptr getelementptr (%owner, ptr null, i64 1) to i64)
  %p = call ptr @calloc(i64 1, i64 %space)
  %failed = icmp eq ptr %p, null
  br i1 %failed, label %bad, label %done
bad:
  call void @sl.oom()
  unreachable
done:
  %fn = getelementptr %owner, ptr %p, i32 0, i32 2
  store ptr %drop, ptr %fn
  call void @sl.link(ptr %p)
  ret ptr %p
}

define internal void @sl.move(ptr %p) {
  call void @sl.unlink(ptr %p)
  call void @sl.link(ptr %p)
  ret void
}

define internal void @sl.release(ptr %p) {
  call void @sl.unlink(ptr %p)
  %fn = getelementptr %owner, ptr %p, i32 0, i32 2
  %cleanup = load ptr, ptr %fn
  %ref = alloca ptr
  store ptr %p, ptr %ref
  call i8 %cleanup(ptr %ref)
  call void @free(ptr %p)
  ret void
}

; A Buffer owns its data exclusively. Reallocation changes the data pointer
; but never the owner stamp, even when a callee grows a borrowed buffer.
define internal ptr @sl.buffer(i64 %n) {
  %data = call ptr @sl.reserve(i64 %n, i64 1)
  %p = call ptr @sl.own(i64 ptrtoint (ptr getelementptr (%seq, ptr null, i64 1) to i64), ptr @sl.drop.buffer)
  %slot = getelementptr %owner, ptr %p, i64 1
  %s = insertvalue %seq zeroinitializer, ptr %data, 0
  %buf = insertvalue %seq %s, i64 %n, 1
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
  call void @sl.publish(ptr %data)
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
  %head = load ptr, ptr @sl.heap
  br label %loop
loop:
  %p = phi ptr [ %head, %entry ], [ %next, %drop ]
  %end = icmp eq ptr %p, null
  br i1 %end, label %done, label %drop
drop:
  %next = load ptr, ptr %p
  call void @free(ptr %p)
  br label %loop
done:
  store ptr null, ptr @sl.heap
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
  call void @sl.clear()
  call void @exit(i32 101)
  unreachable
}

define internal void @sl.oom() noreturn {
  call void @sl.fail(%seq {ptr @sl.oom.msg, i64 23, i64 0}, %seq zeroinitializer)
  unreachable
}

define internal %seq @sl.copy(%seq %a, i64 %stride) {
  %copy = call %seq @sl.duplicate(%seq %a, i64 %stride)
  %data = extractvalue %seq %copy, 0
  call void @sl.publish(ptr %data)
  ret %seq %copy
}

define internal %seq @sl.duplicate(%seq %a, i64 %stride) {
  %p = extractvalue %seq %a, 0
  %m = extractvalue %seq %a, 1
  %dst = call ptr @sl.reserve(i64 %m, i64 %stride)
  %bytes = mul i64 %m, %stride
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %p, i64 %bytes, i1 false)
  %s = insertvalue %seq zeroinitializer, ptr %dst, 0
  %result = insertvalue %seq %s, i64 %m, 1
  ret %seq %result
}

; Remember only a fresh outer allocation owned by this invocation.
; Observing a potentially shared value clears the slot in the caller.
define internal %seq @sl.detach(%seq %a, i64 %stride, ptr %slot) {
  %p = extractvalue %seq %a, 0
  %last = load ptr, ptr %slot
  %known = icmp ne ptr %last, null
  %same = icmp eq ptr %p, %last
  %unique = and i1 %known, %same
  br i1 %unique, label %keep, label %copy
keep:
  ret %seq %a
copy:
  %fresh = call %seq @sl.copy(%seq %a, i64 %stride)
  %data = extractvalue %seq %fresh, 0
  store ptr %data, ptr %slot
  ret %seq %fresh
}

; Writing beyond the longest live prefix cannot modify an older value.
; Forking an earlier snapshot copies its prefix into a new allocation.
define internal %seq @sl.append(%seq %a, %seq %b, i64 %stride) {
  %seq_out = call %seq @sl.extend(%seq %a, %seq %b, i64 %stride, i1 false)
  ret %seq %seq_out
}

define internal %seq @sl.extend(%seq %a, %seq %b, i64 %stride, i1 %exclusive) {
  %p = extractvalue %seq %a, 0
  %m = extractvalue %seq %a, 1
  %cap = extractvalue %seq %a, 2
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
  %left = mul i64 %m, %stride
  %fits = icmp ule i64 %len, %cap
  br i1 %fits, label %snapshot, label %grow
snapshot:
  %slot = getelementptr i64, ptr %p, i64 -1
  %used = load i64, ptr %slot
  %latest = icmp eq i64 %m, %used
  br i1 %latest, label %append, label %grow
grow:
  %space = mul i64 %len, 2
  %fresh = call ptr @sl.reserve(i64 %space, i64 %stride)
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %p, i64 %left, i1 false)
  br i1 %exclusive, label %replace, label %share
replace:
  call void @sl.discard(ptr %p)
  br label %grown
share:
  call void @sl.publish(ptr %fresh)
  br label %grown
grown:
  br label %append
append:
  %dst = phi ptr [%p, %snapshot], [%fresh, %grown]
  %capacity = phi i64 [%cap, %snapshot], [%space, %grown]
  %last = getelementptr i64, ptr %dst, i64 -1
  store i64 %len, ptr %last
  %right = mul i64 %n, %stride
  %tail = getelementptr i8, ptr %dst, i64 %left
  call void @llvm.memcpy.p0.p0.i64(ptr %tail, ptr %q, i64 %right, i1 false)
  %s = insertvalue %seq zeroinitializer, ptr %dst, 0
  %pair = insertvalue %seq %s, i64 %len, 1
  %result = insertvalue %seq %pair, i64 %capacity, 2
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
  %s = call %seq @sl.copy(%seq %a, i64 1)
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
  %buf = call ptr @sl.alloc(i64 40, i64 1)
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
  %out = insertvalue %seq %s, i64 %length, 1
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
  %data = call ptr @sl.alloc(i64 %n, i64 ptrtoint (ptr getelementptr (%seq, ptr null, i64 1) to i64))
  %s = insertvalue %seq zeroinitializer, ptr %data, 0
  %out = insertvalue %seq %s, i64 %n, 1
  store %seq %out, ptr @sl.arguments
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
