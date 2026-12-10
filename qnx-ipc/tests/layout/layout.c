/* Prints the size and field offsets of every QNX structure that qnx-ipc
 * declares in Rust (src/sys.rs). Build with the SDP 8.0 compiler:
 *   qcc -Vgcc_ntox86_64 -o layout layout.c
 * and run it on the target; tests/layout.rs compares the output with the
 * Rust definitions. */
#include <stdio.h>
#include <stddef.h>
#include <sys/neutrino.h>
#include <sys/iomsg.h>
#include <sys/siginfo.h>
#include <sys/dispatch.h>
#include <sys/stat.h>
#include <time.h>

#define S(t) printf("size %s %zu\n", #t, sizeof(t))
#define F(t, f) printf("off %s.%s %zu\n", #t, #f, offsetof(t, f))

int main(void) {
    S(struct _msg_info64);
    F(struct _msg_info64, pid); F(struct _msg_info64, scoid); F(struct _msg_info64, coid);
    F(struct _msg_info64, priority); F(struct _msg_info64, msglen);
    F(struct _msg_info64, srcmsglen); F(struct _msg_info64, dstmsglen); F(struct _msg_info64, type_id);
    S(struct _pulse);
    F(struct _pulse, code); F(struct _pulse, value); F(struct _pulse, scoid);
    S(struct sigevent);
    F(struct sigevent, sigev_coid); F(struct sigevent, sigev_value);
    F(struct sigevent, sigev_code); F(struct sigevent, sigev_priority);
    S(name_attach_t);
    F(name_attach_t, chid);
    S(struct _io_connect);
    F(struct _io_connect, subtype); F(struct _io_connect, ioflag); F(struct _io_connect, path_len);
    F(struct _io_connect, extra_type); F(struct _io_connect, extra_len); F(struct _io_connect, path);
    S(struct _io_read);
    F(struct _io_read, nbytes); F(struct _io_read, xtype);
    S(struct _io_write);
    S(struct _io_devctl);
    F(struct _io_devctl, dcmd); F(struct _io_devctl, nbytes);
    S(struct _io_devctl_reply);
    F(struct _io_devctl_reply, ret_val); F(struct _io_devctl_reply, nbytes);
    S(struct _io_lseek);
    F(struct _io_lseek, whence); F(struct _io_lseek, offset);
    S(struct _io_stat);
    S(struct _io_dup);
    S(struct _msg_info_hdr);
    S(struct __stat_t64_2008);
    F(struct __stat_t64_2008, st_size); F(struct __stat_t64_2008, st_mode);
    F(struct __stat_t64_2008, st_nlink); F(struct __stat_t64_2008, st_blocks);
    F(struct __stat_t64_2008, st_mtim); F(struct __stat_t64_2008, st_ctim);
    S(struct itimerspec);
    return 0;
}
