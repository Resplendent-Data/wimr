#pragma once
#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

// Wire records shared with host.blood. Intervals use monotonic nanoseconds.
typedef struct {
    uint64_t time, wall, user, kernel, total, cores, gpu_cores, mac, missing;
    double ram, used, a, b, swap, pressure, gpu, render, tile, watts;
    double percent, remaining, capacity, flow;
    uint64_t battery, minutes, source;
    uint64_t disk, read_bytes, write_bytes;
} Machine;
typedef struct {
    uint64_t pid, start, cpu, energy, bytes, stamp, estimated;
    uint64_t disk, read_bytes, write_bytes;
} Proc;
typedef struct { uint64_t client, pid, busy, engine, capacity; } Client;
typedef struct {
    double w, h, x, y, scroll;
    uint64_t dark, focused, visible, key;
} Event;

static uint64_t nanos(clockid_t clock) {
    struct timespec t;
    clock_gettime(clock, &t);
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
static inline Machine fresh(void) {
    return (Machine){ .time=nanos(CLOCK_MONOTONIC), .wall=time(NULL),
        .gpu=-1, .render=-1, .tile=-1, .watts=-1, .percent=-1,
        .swap=-1, .pressure=-1 };
}
static inline size_t copy_text(const char *s, uint8_t *out, size_t cap) {
    size_t n = strlen(s);
    if (n > cap) return 0;
    memcpy(out,s,n);
    return n;
}

uint64_t wm_read(Machine *, size_t, Proc *, size_t);
uint64_t wm_clients(Client *, size_t);
uint64_t wm_string(uint64_t kind, uint64_t pid, uint8_t *, size_t);
uint64_t wm_open(uint64_t preview);
uint64_t wm_save(const uint8_t *,size_t);
uint64_t wm_next(Event *, size_t);
void wm_status(const uint8_t *,size_t,const uint8_t *,size_t,const uint8_t *,size_t,const uint8_t *,size_t,
               const uint8_t *,size_t,const uint8_t *,size_t);
void wm_begin(void);
void wm_end(void);
void wm_box(double,double,double,double,double,uint32_t,uint32_t);
void wm_text(double,double,double,double,uint64_t,uint32_t,const uint8_t *,size_t);
void wm_line(double,double,double,double,double,uint32_t);
void wm_icon(double,double,const uint8_t *,size_t);
