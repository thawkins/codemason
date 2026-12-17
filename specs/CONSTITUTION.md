# Constitution

Immutable architectural principles that govern generated implementations.
These articles constrain how plans and tasks are structured.

## Article 1: Library-First

Depend on libraries, not frameworks. Avoid vendor lock-in. Prefer composing from small libraries over building monolithic subsystems.

## Article 2: Simplicity

Do the simplest thing that works. No speculative abstractions. If a senior engineer would say it is overcomplicated, simplify.

## Article 3: Anti-Abstraction

Abstract only when you have three concrete examples. No premature abstraction for single-use code.

## Article 4: Integration-First Testing

Test through public interfaces. Test the integration, not the implementation. Write tests before source files.

## Article 5: Constitutional Amendment Process

Amendments require a dated changelog entry and version increment. Existing articles are immutable unless amended through this process.

---

*Amendments require a dated changelog entry and version increment.*
