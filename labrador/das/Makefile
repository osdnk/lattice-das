CC = clang
CFLAGS += -std=gnu2x -Wall -Wextra -Wmissing-prototypes -Wredundant-decls \
  -Wshadow -Wpointer-arith -Wno-unused-function -Wfatal-errors -flto \
  -fwrapv -ffast-math -march=native -mtune=native -O3 -DNDEBUG

# Labrador sources from the sibling labrador-das directory.
LABRADOS ?= ../labrador-das

LABRADOS_SOURCES = das.c dachshund.c pack.c labrador_core.c labradoodle.c \
  labrador.c labrador_tail.c timing.c proofsystem.c constraints.c comkey.c \
  data.c polx.c poly.c polz.c aesctr.c randombytes.c fips202.c ntt.c \
  jlproj.c gaussian.c rejection.c lnp.c
LABRADOS_SRCS = $(addprefix $(LABRADOS)/,$(LABRADOS_SOURCES))

RS_ENCODE_DIR = rs-encode/target/release

.PHONY: all clean check FORCE

all: bench_das check_das

$(RS_ENCODE_DIR)/libdas_encode.so: rs-encode/src/rs_encode.rs \
                                    rs-encode/src/ffi.rs \
                                    rs-encode/src/params.rs \
                                    rs-encode/src/lib.rs \
                                    rs-encode/Cargo.toml
	cd rs-encode && cargo build --release

# Provenance bench_das prints: flags, labrados commit and a hash
# of the demo sources. Regenerated on every make, rewritten only on change.
demo/build_info.h: FORCE
	@{ \
	  echo '#define BUILD_CFLAGS "$(CFLAGS)"'; \
	  echo '#define BUILD_LABRADOS_DESCRIBE "'$$(git -C $(LABRADOS) describe --always --dirty 2>/dev/null || echo unknown)'"'; \
	  echo '#define BUILD_SRC_SHA256 "'$$(cat demo/bench_das.c demo/check_das.c demo/das_setup.h | sha256sum | cut -d' ' -f1)'"'; \
	} > demo/build_info.h.tmp
	@cmp -s demo/build_info.h.tmp demo/build_info.h 2>/dev/null && rm -f demo/build_info.h.tmp \
	  || mv demo/build_info.h.tmp demo/build_info.h

bench_das: demo/bench_das.c demo/das_setup.h demo/build_info.h rs-encode/das_encode.h \
           $(RS_ENCODE_DIR)/libdas_encode.so $(LABRADOS_SRCS) $(wildcard $(LABRADOS)/*.h)
	$(CC) $(CFLAGS) -Idemo -I$(LABRADOS) -Irs-encode demo/bench_das.c $(LABRADOS_SRCS) \
	  -L$(RS_ENCODE_DIR) -Wl,-rpath,$(abspath $(RS_ENCODE_DIR)) -ldas_encode \
	  -o $@ -lm

# Tamper tests, same sources and flags as bench_das.
check_das: demo/check_das.c demo/das_setup.h rs-encode/das_encode.h \
           $(RS_ENCODE_DIR)/libdas_encode.so $(LABRADOS_SRCS) $(wildcard $(LABRADOS)/*.h)
	$(CC) $(CFLAGS) -I$(LABRADOS) -Irs-encode demo/check_das.c $(LABRADOS_SRCS) \
	  -L$(RS_ENCODE_DIR) -Wl,-rpath,$(abspath $(RS_ENCODE_DIR)) -ldas_encode \
	  -o $@ -lm

check: check_das
	./check_das

clean:
	rm -rf scripts/__pycache__
	rm -f bench_das check_das demo/build_info.h demo/build_info.h.tmp
	cd rs-encode && cargo clean
