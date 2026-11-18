# LaBRADOR with Data Availability Sampling

This artifact is a fork of the public LaBRADOR implementation at [lazer-crypto/labrador](https://github.com/lazer-crypto/labrador), taken at upstream commit `18b6814` ("lnp.c: increase N"). It adds the components needed to prove a lattice-based data availability sampling (DAS) statement with LaBRADOR. These are Reed–Solomon parity constraints over the encoded data table, a Merkle–Ajtai tree over its columns, and a leaf commitment that binds the table before the parity challenges are derived. The protocols of the proof systems are unchanged. Edits to existing files are limited to the hooks the DAS constraints need and a few small fixes, all listed below.

**New files**
- `das.c`, `das.h`: the DAS layer, covering leaf loading, ring inversion, parity challenges and constraints, the Merkle–Ajtai tree (build, paths, verification, constraints) and the leaf commitment.
- `test_das_*.c`, `test_das_load_leaves_golden.h`, `test_comkey.c`: tests for the above.
- `warmup.S`: the AVX-512 warm-up routine declared in `cpucycles.h` and referenced by the upstream `Makefile`, but missing from the upstream tree.

**Modified files** (all other files are identical to upstream `18b6814`)
- `comkey.c`, `comkey.h`: the commitment key is now generated so that entry `x` depends only on `x`, not on the order of the calls that grew it. A key generated in a single call is identical to upstream's. A second key, `das_key`, is derived the same way from a different seed for the tree matrices.
- `constraints.c`, `constraints.h`, `lnp.c`: commitment constraints carry an optional key pointer (`NULL` selects `comkey`, as before). `comcnst_copy` now also copies `b` and the key.
- `proofsystem.c`, `proofsystem.h`, `labrador.c`, `labrador_tail.c`: upstream set the transcript hash to the hash of the JL projection alone, discarding the earlier transcript state. A new `update_hash_bytes` helper now hashes the previous state together with the projection, so the challenges depend on the whole transcript. This changes the Fiat–Shamir transcript compared with upstream.
- `labradoodle.c`: the aggregated JL matrix is reduced to centred form before use, which prevents a CRT overflow for large inputs.
- `dachshund.c`: `len_exact_total` is initialised when there are no exact or quadratic constraints.
- `Makefile`, `.gitignore`: build and clean targets for the new tests.

## Requirements

> [!NOTE]
> This implementation can only be compiled for and run on CPUs that support the AVX-512 instruction set.

## Building and testing

To build and run all DAS tests:
```bash
make das-tests
```
This builds each test and runs it in turn. Each one prints `all checks PASSED` on success, and the run stops at the first failure. `test_das_parity` takes about half a minute; the others finish in a second or two.

Individual tests can also be built with `make <name>` and run as `./<name>`:

| Test | Checks |
|---|---|
| `test_comkey` | commitment key entries do not depend on the order of the calls that grew the key |
| `test_das_load_leaves` | leaf witnesses match a fixed golden vector, and LaBRADOR accepts them as a witness |
| `test_das_ring_inverse` | inversion in R_q, including correct failure on zero divisors |
| `test_das_challenges` | parity challenges are binary, deterministic in the transcript hash, and depend on every bit of it |
| `test_das_parity` | RS parity constraint: codewords prove and verify, corrupted tables are rejected |
| `test_das_tree` | Merkle–Ajtai tree build, paths and verification, plus an end-to-end proof with tree and parity constraints |
| `test_das_wcom` | full pipeline with the leaf commitment, tamper rejection, and separation of the tree key from `comkey` |