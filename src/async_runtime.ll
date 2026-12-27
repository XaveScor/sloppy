; One driver slot per async entry. Starting a child replaces the current
; handle. Completion restores the caller. A native wait yields with the
; current handle unchanged and runs on this thread at the next resume.
declare token @llvm.coro.id(i32, ptr, ptr, ptr)
declare ptr @llvm.coro.begin(token, ptr)
declare ptr @llvm.coro.free(token, ptr)
declare i64 @llvm.coro.size.i64()
declare i8 @llvm.coro.suspend(token, i1)
; The two-argument form is upgraded by LLVM to the local intrinsic ABI
; (three arguments with an i1 or void result, depending on the version).
declare i1 @llvm.coro.end(ptr, i1)
declare void @llvm.coro.resume(ptr)

define internal void @sl.drive(ptr %driver) {
entry:
  br label %next
next:
  %frame = load ptr, ptr %driver
  %done = icmp eq ptr %frame, null
  br i1 %done, label %stop, label %run
run:
  call void @llvm.coro.resume(ptr %frame)
  br label %next
stop:
  ret void
}

; Frames must outlive suspension but can be freed as soon as they return,
; including in loops that perform many short waits.
define internal ptr @sl.new_frame(i64 %size) {
;bench   call void @sl_bench_event(i64 0, i64 %size)
  %frame = call ptr @calloc(i64 1, i64 %size)
  %failed = icmp eq ptr %frame, null
  br i1 %failed, label %bad, label %done
bad:
  call void @sl.oom()
  unreachable
done:
  ret ptr %frame
}
