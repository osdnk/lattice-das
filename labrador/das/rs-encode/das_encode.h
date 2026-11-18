#pragma once
#include <stdint.h>
#include <stddef.h>

void      das_init(void);
int       das_encode_table(uint64_t *out, const uint64_t *data,
                           size_t rows, size_t m, size_t l);
uint64_t  das_modulus(void);
