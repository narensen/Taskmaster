# Long memory

Two questions: is the right old chat found, and does a real bot then use it?

## Is it found?

[LongMemEval](https://github.com/xiaowu0162/LongMemEval) (the cleaned S file) has questions about things said
in old chats, and names the chats that hold the answer. All 19,195 chats of the file go into one memory:
400,608 passages, 1.0 GB. Each question is then asked over that person's own chats and all chats that
belong to nobody, about 9,700. The other people in the file are left out, because "my dentist" is a
different one for each of them.

29 December 2026, release build, laptop with an RTX 4060, `embeddinggemma` through Ollama, 470 questions:

| | Words only | Words and meaning |
| --- | --- | --- |
| Right chat first | 310 (66%) | 345 (73%) |
| Right chat among six | 388 (83%) | 423 (90%) |
| **Right chat among ten, what a bot gets** | 405 (86%) | **435 (93%)** |
| Every chat the answer needs, among ten | | 377 (80%) |
| A passage from the very lines that answer, among ten | | 382 (81%) |
| Median time | 0.07 s | 0.12 s |

A bot is given about 2,500 tokens per question (counted on 40 of them with one local model's tokenizer; the
largest was 3,700). All the chats searched would be about 15 million, that person's own about 120,000.

What this does not say:

- It is how often the chat is *found*, not how often a bot answers rightly. It is our own setup, so the
  numbers cannot be set beside published LongMemEval scores.
- The ranking was tuned while looking at these questions. Others may do a little worse.
- 342 of the 882 answer chats are in the file twice, word for word. Finding either copy counts.
- 30 more questions have no answer. For 70% of them the search still returned something that looked close.
  The bot has to read the passages and say that it is not there; the test below checks that.
- The weakest kind is taste ("what would I like?"): 23 of 30.
- The first reading for meaning is slow, 70 to 90 passages a second here, and goes on in the background.
  Words can be searched at once.

To run it, put `longmemeval_s_cleaned.json` into a folder as `s.json`. The first run takes over an hour, and
the memory stays in that folder for the next.

    ollama pull embeddinggemma
    TM_MEMORY_BENCH=<folder> cargo test --release -p tm-daemon --lib bench_memory -- --ignored --nocapture

## Is it used?

`bot.py` gives a real bot four old notes and asks six questions in a throwaway home. Four have an answer, one
of them a rent that was changed later. Two have none, and there the bot must say so.

    python3 bench/memory/bot.py --daemon target/release/tm-daemon --engine agy

6 of 6 with `agy` on 29 December 2026, in two runs. Six questions are a check, not a score.
