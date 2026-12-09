# ADR-0003: User-session collector before service
Status: proposed; native evidence required. Windows session-local mappings may be inaccessible from service session 0. Start with ordinary user process, later service/collector split if needed. No privilege elevation at runtime. One executable, multiple subcommands. Verify with actual game before deciding topology.
