#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=================================================================="
echo "  Blocks (.blk) vs Python 3.12 vs Native Rust — Speed Benchmark"
echo "  Workload: Sieve of Eratosthenes (N=1,000,000) + Collatz (300,000)"
echo "=================================================================="

# 1. Python 3.12 baseline
cat > "$TMP_DIR/bench.py" << 'EOF'
import time

def count_primes_sieve(limit: int) -> int:
    is_prime = [True] * (limit + 1)
    is_prime[0] = False
    is_prime[1] = False
    p = 2
    while p * p <= limit:
        if is_prime[p]:
            multiple = p * p
            while multiple <= limit:
                is_prime[multiple] = False
                multiple += p
        p += 1
    count = 0
    for i in range(2, limit + 1):
        if is_prime[i]:
            count += 1
    return count

def longest_collatz_checksum(limit: int) -> int:
    checksum = 0
    for start in range(1, limit + 1):
        n = start
        steps = 0
        while n > 1:
            if n % 2 == 0:
                n = n // 2
            else:
                n = 3 * n + 1
            steps += 1
        checksum += steps
    return checksum

t0 = time.perf_counter()
primes = count_primes_sieve(1_000_000)
collatz = longest_collatz_checksum(300_000)
elapsed_ms = int((time.perf_counter() - t0) * 1000)
print(f"[Python 3.12]      primes={primes} | collatz={collatz} | elapsed={elapsed_ms}ms")
EOF

# 2. Hand-written idiomatic Rust baseline
cat > "$TMP_DIR/bench.rs" << 'EOF'
use std::time::Instant;

fn count_primes_sieve(limit: usize) -> i64 {
    let mut is_prime = vec![true; limit + 1];
    is_prime[0] = false;
    is_prime[1] = false;
    let mut p = 2usize;
    while p * p <= limit {
        if is_prime[p] {
            let mut multiple = p * p;
            while multiple <= limit {
                is_prime[multiple] = false;
                multiple += p;
            }
        }
        p += 1;
    }
    let mut count = 0i64;
    for i in 2..=limit {
        if is_prime[i] {
            count += 1;
        }
    }
    count
}

fn longest_collatz_checksum(limit: i64) -> i64 {
    let mut checksum = 0i64;
    for start in 1..=limit {
        let mut n = start;
        let mut steps = 0i64;
        while n > 1 {
            if n % 2 == 0 {
                n /= 2;
            } else {
                n = 3 * n + 1;
            }
            steps += 1;
        }
        checksum += steps;
    }
    checksum
}

fn main() {
    let t0 = Instant::now();
    let primes = count_primes_sieve(1_000_000);
    let collatz = longest_collatz_checksum(300_000);
    let elapsed_ms = t0.elapsed().as_millis();
    println!("[Hand-written Rust] primes={primes} | collatz={collatz} | elapsed={elapsed_ms}ms");
}
EOF

# Compile Blocks & Rust binaries
"$ROOT_DIR/target/release/blocks" build "$ROOT_DIR/examples/03_prime_benchmark.blk" -o "$TMP_DIR/blocks_bench" > /dev/null
rustc -C opt-level=3 "$TMP_DIR/bench.rs" -o "$TMP_DIR/rust_bench"

echo ""
python3 "$TMP_DIR/bench.py"
printf "[Blocks Native]    "
"$TMP_DIR/blocks_bench"
"$TMP_DIR/rust_bench"
echo ""
