#include <fcntl.h>
#include <sys/mman.h>

/// Opens memory that lasts until the next restart, or makes it. Swift can't call `shm_open` itself, because
/// that takes a varying number of arguments.
static inline int openSharedMemory(const char *name) { return shm_open(name, O_RDWR | O_CREAT, 0600); }
