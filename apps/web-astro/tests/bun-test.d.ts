/**
 * Ambient `bun:test` surface used by this package's unit tests. The lockfile
 * does not carry `@types/bun`, so `bunx tsc --noEmit` needs these declarations
 * to typecheck `bun test` files. Matchers cover the syntax used in `tests/`.
 */
declare module "bun:test" {
  export interface MatchResult {
    not: MatchResult;
    toBe(expected: unknown): void;
    toEqual(expected: unknown): void;
    toStrictEqual(expected: unknown): void;
    toBeDefined(): void;
    toBeUndefined(): void;
    toBeNull(): void;
    toBeTruthy(): void;
    toBeFalsy(): void;
    toBeTypeOf(
      expected: "string" | "number" | "bigint" | "boolean" | "symbol" | "undefined" | "object" | "function",
    ): void;
    toBeInstanceOf(expected: unknown): void;
    toBeGreaterThan(expected: number): void;
    toBeGreaterThanOrEqual(expected: number): void;
    toBeLessThan(expected: number): void;
    toBeLessThanOrEqual(expected: number): void;
    toContain(expected: unknown): void;
    toHaveLength(expected: number): void;
    toMatch(pattern: RegExp | string): void;
    /**
     * `bun test` accepts a message, a pattern, or an error class. `never[]` is
     * the standard trick that lets any constructor be passed here.
     */
    toThrow(expected?: string | RegExp | (new (...args: Array<never>) => Error)): void;
  }

  export function expect(value?: unknown): MatchResult;

  export function describe(name: string, factory: () => void | Promise<void>): void;
  export function it(name: string, fn: () => void | Promise<void>): void;
  export function test(name: string, fn: () => void | Promise<void>): void;
  export function beforeAll(fn: () => void | Promise<void>): void;
  export function afterAll(fn: () => void | Promise<void>): void;
  export function beforeEach(fn: () => void | Promise<void>): void;
  export function afterEach(fn: () => void | Promise<void>): void;
}
