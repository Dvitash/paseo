// Linux libc syscall(2) is variadic. OMP's native pkill uses it for pidfds.
// Dispatch by syscall number *before* entering C, rather than guessing how many
// arguments to consume with va_arg. Other calls use the normal Linux register
// shuffle, kernel entry and -errno convention. No per-call symbol lookup.
#include <sys/syscall.h>

.text
.globl syscall
.hidden paseo_raw_syscall
.globl paseo_raw_syscall
.hidden paseo_syscall_error
.type syscall, %function
.type paseo_raw_syscall, %function
#if defined(__aarch64__)
syscall:
    hint #34 // bti c
    cmp x0, #SYS_pidfd_send_signal
    b.eq .Lpidfd
    cmp x0, #SYS_kill
    b.eq .Lkill
paseo_raw_syscall:
    mov x8, x0
    mov x0, x1
    mov x1, x2
    mov x2, x3
    mov x3, x4
    mov x4, x5
    mov x5, x6
    svc #0
    cmn x0, #4095
    b.cs paseo_syscall_error
    ret
.Lpidfd:
    mov x0, x1
    mov x1, x2
    mov x2, x3
    mov x3, x4
    b paseo_pidfd_signal
.Lkill:
    mov x0, x1
    mov x1, x2
    b paseo_kill
#elif defined(__x86_64__)
syscall:
    endbr64
    cmp $SYS_pidfd_send_signal, %rdi
    je .Lpidfd
    cmp $SYS_kill, %rdi
    je .Lkill
paseo_raw_syscall:
    mov %rdi, %rax
    mov %rsi, %rdi
    mov %rdx, %rsi
    mov %rcx, %rdx
    mov %r8, %r10
    mov %r9, %r8
    mov 8(%rsp), %r9
    syscall
    cmp $-4095, %rax
    jae .Lerror
    ret
.Lerror:
    mov %rax, %rdi
    jmp paseo_syscall_error
.Lpidfd:
    mov %rsi, %rdi
    mov %rdx, %rsi
    mov %rcx, %rdx
    mov %r8, %rcx
    jmp paseo_pidfd_signal
.Lkill:
    mov %rsi, %rdi
    mov %rdx, %rsi
    jmp paseo_kill
#else
#error Unsupported Linux syscall ABI
#endif
.section .note.GNU-stack,"",%progbits
