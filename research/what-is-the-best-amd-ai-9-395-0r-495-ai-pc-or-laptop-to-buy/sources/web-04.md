# Web source

- URL: https://myminingrig.com/ai-rigs/guides/best-ai-pc
- Title: Best AI PC for Local LLMs (2026) - MyMiningRig
- Author(s): Richard Baxter
- Language: English
- Published (UTC): 2026-07-18T00:00:00+00:00
- Captured (UTC): 2026-12-26T05:57:37.870221453+00:00
- Relevance: High - title matches query


```text
AI Rigs · Buyer’s guide

Updated 27 November 2026 · prices read 27 November 2026

I run my local models on a pair of RTX 4090s modded to 48GB, in a big tower I built myself. More recently I've had an AI mini PC running models on my desk as well, the MSI PRO MAX EDGE AI+, which I tested for a review on Houtini. It writes at roughly a third of the tower's speed, but it's quiet and it uses a fraction of the power, and I think boxes like it are where desktop AI is going. When the tower's GPUs are working I can hear the fans from the next office.

There's an MSI EdgeXpert on my bench too, not tested yet. Which machine to buy depends on what you need from it, on memory and bandwidth, on which models fit in how much memory, and on the OS and software each box runs.

AI PC or a graphics card?
Buying a PC for AI isn't the same job as buying one for gaming, or a plain work machine. What you're buying is VRAM, because that decides how big a model you can hold.

If the models you run fit in 24GB, a graphics card is still the better buy. An RTX 3090 has 24GB and 936 GB/s of memory bandwidth, against 273 GB/s in the NVIDIA DGX Spark, so a model that fits on the card writes faster there. Qwen3-32B at Q4_K_M is a 19.76GB file, which fits with about 4GB left, and gpt-oss-20b is 13.76GB.

NVIDIA GeForce RTX 3090 (used)

Image: NVIDIA
Llama 3.3 70B at Q4_K_M is 42.52GB, and no 24GB card holds that. A 128GB box on the Ryzen AI Max+ 395 (AMD's chip, often called Strix Halo) gives 96GB to the GPU, the Spark has 128GB, the Framework Desktop goes to 192GB and the Mac Studio with M5 Ultra to 512GB, all in something that sits on the desk.

Memory size, bandwidth and mixture-of-experts
You can load whatever fits in your machine's memory, and how quickly it then writes is down to memory bandwidth. Decode is memory-bound, so the speed the weights move from memory to the GPU sets the pace.

These machines use unified memory, which is one pool shared by the CPU and the GPU, and they trade bandwidth for capacity. A Ryzen AI Max+ 395 works out at 256 GB/s in theory and the Spark is 273 GB/s, where a 3090 has 936 GB/s and an RTX PRO 6000 Blackwell has 1,792 GB/s across 96GB. lhl measured about 215 GB/s of that 256 GB/s on a pre-production Framework Desktop with the 395 and 128GB. The exception is the Mac Studio with M5 Ultra at 1.2 TB/s, while the M5 Max has 460 GB/s or 614 GB/s depending on the GPU.

Apple Mac Studio

Image: Apple
A mixture-of-experts (MoE) model uses only some of its parameters for each token, the active ones. All of the weights still have to be loaded, so the memory need stays high, but far less is read per token. gpt-oss-120b has 117B parameters with 5.1B active, and Qwen3-Coder-Next has 80B with 3B active.

The Houtini review of the MSI tested MoE and dense models (the loan unit, 96GB to the GPU, Windows 11, llama.cpp on Vulkan). gpt-oss-120b wrote at 55.0 tok/s and Qwen3-Coder-Next at Q8 wrote at 43.2 tok/s, while the dense Qwen3.6-27B, a far smaller model, managed 13.3 tok/s at Q4.

Which models fit in how much memory
On a 128GB Ryzen AI Max+ 395 box, 96GB is the most the GPU gets as dedicated memory; it can address 112GB, but the highest performance comes from keeping the work within 96GB. The MSI loan unit shipped set that way, which left Windows 11 with 31.6GB. AMD's own ceiling for the chip is a 4-bit model of up to 128B parameters, or 32B at FP16.

Memory
Machines
Fits (weights)
Doesn't fit
24GB
A used RTX 3090
Qwen3-32B Q4_K_M (19.76GB), Qwen3.6-27B Q4_K_M (16.82GB), gpt-oss-20b (13.76GB)
Llama-3.3-70B Q4_K_M (42.52GB)
32GB
Mac mini M6 (32GB), RTX 5090
Qwen3.6-27B Q8_0 (28.60GB)
Llama-3.3-70B Q4_K_M (42.52GB)
64GB
Mac mini M5 Pro, Mac Studio M5 Max (64GB)
Llama-3.3-70B Q4_K_M (42.52GB), Qwen3-Coder-Next Q4_K_M (48.53GB)
gpt-oss-120b (63.39GB, leaves 0.61GB)
96GB for the GPU (of 128GB)
Ryzen AI Max+ 395 boxes
gpt-oss-120b (63.39GB), Qwen3-Coder-Next Q8_0 (84.81GB)
Qwen3-Coder-Next BF16 (159.36GB)
128GB
GB10 boxes, Mac Studio M5 Max (128GB)
gpt-oss-120b, Qwen3-Coder-Next Q8_0 (84.81GB)
Qwen3-Coder-Next BF16 (159.36GB)
192GB
Framework Desktop PRO 495
Qwen3-Coder-Next BF16 (159.36GB), Llama 70B at BF16 (about 140GB)
-
256 or 512GB
Mac Studio M5 Ultra
Both BF16 models above
-
File sizes from the Hugging Face model listings. Weights only: the context (KV cache) and the operating system need room on top.
OS and software: CUDA, ROCm or MLX
Out of the box, the Spark, the ASUS Ascent GX10 and the MSI EdgeXpert come with DGX OS, which is NVIDIA's Linux built on Ubuntu 24.04, with CUDA 13.0 and TensorRT-LLM already installed, so none of them arrives with Windows. The chip inside all three is NVIDIA's GB10, which the Gigabyte AI Atom uses as well, and its CPU is Arm, so whatever you run on it needs an Arm build. Ollama lists GB10 as supported.

The Ryzen AI Max+ 395 boxes are x86, and AMD supports the chip on Windows 11 and on Linux. The MSI and the Beelink GTR9 Pro ship with Windows 11, and Framework lets you bring your own OS. vLLM has no native Windows build and runs fully on Linux only, where this chip needs ROCm 7.0.2 or above. Ollama uses ROCm on Linux, but its Windows ROCm list doesn't cover Ryzen AI parts, which leaves Vulkan. llama.cpp builds for Vulkan, or for HIP, which needs ROCm. ROCm 7.2.1 now covers the chip on Windows for PyTorch, and it's the first release AMD supports on Strix Halo under WSL.

On the MSI under Windows 11, the Houtini review found that vLLM wouldn't run, Docker couldn't reach the GPU, and the Vulkan build of llama.cpp did the work.

MSI PRO MAX EDGE AI+

Image: MSI
Macs run llama.cpp and Ollama on Metal, and MLX is Apple's own framework for Apple silicon. vLLM reaches a Mac's GPU only through a community plugin with MLX underneath.

If you're a beginner, I think LM Studio is ideal, because it looks after the loading for you and recommends the models your setup can run. It runs on macOS, Windows and Linux, on x64 and on Arm.

Platform
OS
GPU stack
llama.cpp
Ollama
vLLM
LM Studio
Ryzen AI Max+ 395 boxes
Windows 11 or Linux
ROCm 7.2.1 or Vulkan
Vulkan or HIP (ROCm)
ROCm on Linux; Vulkan on Windows
Linux with ROCm 7.0.2+; not Windows
Windows and Linux
GB10 boxes (Spark, GX10, EdgeXpert)
DGX OS (Ubuntu 24.04)
CUDA 13.0
CUDA
Yes (GB10 listed)
-
Linux ARM64
Mac Studio and Mac mini
macOS
Metal and MLX
Metal, on by default
Metal
vLLM-Metal plugin (community)
Apple silicon
From AMD, NVIDIA and Apple, and the llama.cpp, Ollama, vLLM and LM Studio docs, read 27 November 2026.
The best AI PC for local LLMs, by what you need
Machine
Chip
Memory
Bandwidth
OS
UK
US
MSI PRO MAX EDGE AI+
Ryzen AI Max+ 395
128GB
256 GB/s
Windows 11
£4,399.99
$4,999 (out of stock)
Framework Desktop
Ryzen AI Max+ 395
64 or 128GB
256 GB/s
Windows or Linux
£3,449 (out of stock)
$3,449 (out of stock)
GMKtec EVO-X2
Ryzen AI Max+ 395
128GB
256 GB/s
-
-
$3,499.99
Beelink GTR9 Pro
Ryzen AI Max+ 395
128GB
256 GB/s
Windows 11 Pro
-
$4,299
Framework Desktop PRO 495
Ryzen AI Max+ PRO 495
192GB
273 GB/s
Windows or Linux
£6,799 (pre-order)
$6,799 (pre-order)
ASUS Ascent GX10
NVIDIA GB10
64 or 128GB
273 GB/s
DGX OS (Ubuntu)
£6,499.99
$8,199.99 (2TB)
NVIDIA DGX Spark
NVIDIA GB10
128GB
273 GB/s
DGX OS (Ubuntu)
out of stock
$6,950 (out of stock)
Mac Studio
M5 Max
36 to 128GB
460 or 614 GB/s
macOS
from £2,499
from $2,499
Mac Studio
M5 Ultra
96 to 512GB
1.2 TB/s
macOS
from £5,499
from $5,499
Mac mini
M5 Pro
up to 64GB
307 GB/s
macOS
-
from $1,699
Corsair VENGEANCE a8200 (prebuilt tower)
RTX 5090 + Ryzen 9 9950X3D2
32GB VRAM + 96GB DDR5
1,792 GB/s (card)
Windows 11 Pro
-
-
Used RTX 3090 (card only)
GA102
24GB GDDR6X
936 GB/s
your PC
-
$1,949.99 renewed
Prices read 27 November 2026. Ryzen AI Max+ 395 boxes give the GPU up to 96GB of their 128GB. Bandwidth is the maker's figure, or worked out from the memory bus where the maker doesn't state it.
Best value: a Ryzen AI Max+ 395 mini PC
The Framework Desktop, the GMKtec EVO-X2, the Beelink GTR9 Pro and the MSI all run the Ryzen AI Max+ 395 with 128GB, and up to 96GB of it for the GPU. So the choice comes down to chassis, ports, OS and where you can buy one.

In the photo below the meter reads 118.5W at the wall with the MSI flat out, from the Houtini review. In the same review, ten minutes of four-stream generation on Qwen3-Coder-Next held a mean of 79.1 tok/s in total across the four streams, and the last fifth of the run was no slower than the first, so it wasn't throttling. I could run a larger model on it at a good rate under Windows, without the heat, fan noise and power draw of several GPUs in a standard PC.

The Framework Desktop is built on a standard Mini-ITX board and comes with Windows or with no OS, ready for your own Linux install. The Beelink has dual 10GbE and dual USB4, which Beelink pitches for clustering. The EVO-X2 is rated at 120W sustained. Price per GB of memory is lower here than on the Spark. The four are in the boxes below.

The MSI PRO MAX EDGE AI+ flat out: 118.5W at the wall, measured for the Houtini review on 24 November 2026.
Best for CUDA: a GB10 box
The GB10 boxes are one chip in different chassis. The Spark has 128GB of unified memory at 273 GB/s, and the GX10 and the EdgeXpert match it. NVIDIA says the Spark is for AI developers, researchers, data scientists and students. A big model fits in 128GB, but at 273 GB/s a dense one writes slowly.

For bigger models, up to four units cluster over ConnectX-7, two or three with direct QSFP cables and four through a 200GbE switch. NVIDIA's ceiling is 200B parameters for one unit and 700B for four. For two, its user guide says 405B and its product page says 400B.

The GX10 comes with 1TB, 2TB or 4TB in its single M.2 slot. The EdgeXpert is on my bench, not tested yet. NVIDIA rates the Spark's noise at 29 dB operating and 13 dB at idle.

Most memory: the Mac Studio
The Mac Studio with M5 Ultra has 1.2 TB/s, which is more than a 3090's 936 GB/s, and it starts at 96GB with 256GB or 512GB as options. At 256GB, Qwen3-Coder-Next fits at BF16. The Mac Studio with M5 Max is 614 GB/s with the 40-core GPU, and it goes up to 128GB.

mlx-lm generates text and fine-tunes on Apple silicon, and for large models it needs macOS 15 or later. If a big model won't stay in memory, you can raise the wired limit with sysctl iogpu.wired_limit_mb.

One route past 128GB without Apple is the Framework Desktop with the Ryzen AI Max+ PRO 495 at 192GB. Its memory works out at 273 GB/s in theory, the same as the Spark's, and Qwen3-Coder-Next at BF16 fits with about 32GB left. It's on pre-order at the time of writing.

Mac Studio (M5 Max)

36 to 128GB, 460 or 614 GB/s, macOS

UK: From £2,499 at Apple (launch price)

US: $2,299 on Amazon US (36GB)
Mac Studio (M5 Ultra)

96GB, up to 512GB, 1.2 TB/s, macOS

UK: From £5,499 at Apple (launch price)

US: From $5,499 at Apple (launch price)
Framework Desktop (Max+ PRO 495, 192GB)

192GB LPDDR5x-8533, Windows or Linux

UK: £6,799 at Framework, pre-order

US: $6,799 at Framework, pre-order
Small and cheap: the Mac mini
The Mac mini with M5 Pro tops out at 64GB and 307 GB/s. 64GB holds Llama 3.3 70B at Q4_K_M with about 21GB left, or Qwen3-Coder-Next at Q4_K_M with about 15GB left. gpt-oss-120b leaves 0.61GB, which is no room for context, so count it out. The Mac mini with M6 goes to 32GB at 170 GB/s, and 32GB won't take Llama 3.3 70B at Q4_K_M.

Mac mini (M5 Pro)

Up to 64GB, 307 GB/s, macOS

US: $1,549 on Amazon US (24GB); from $1,699 at Apple
If your models fit in 24GB: a used RTX 3090
A used RTX 3090 in the PC you already have has more memory bandwidth than any box here except the Mac Studio with M5 Ultra. The 3090 has 936 GB/s, against 1.2 TB/s for the Ultra and 614 GB/s for the top M5 Max. A renewed card is about a quarter of the price of a Spark and a little over half of a 128GB Framework Desktop or EVO-X2. It does need a PC to go in, and it's a 350W card.

Prebuilt with a big GPU: an RTX 5090 tower
If your models have outgrown a 3090's 24GB and you want a graphics card's memory bandwidth on a Windows desktop without building one, the Corsair VENGEANCE a8200 comes with an RTX 5090 and Windows 11 Pro. The 5090 has 32GB of VRAM at a rated 1,792 GB/s, nearly twice the 3090's bandwidth and around seven times that of a GB10 or Ryzen AI Max+ 395 box.

Llama 3.3 70B at Q4_K_M doesn't fit on the card, so part of its weights goes to the a8200's 96GB of system RAM. That's where llama.cpp keeps the layers it can't store in VRAM, and Ollama shows the GPU/CPU split. Open-source harnesses run large models beyond the GPU's VRAM now, but they absolutely crawl along, some as slow as 0.3 tok/s. The card alone is rated at 575W, and the a8200 ships a 1200W supply, against the MSI's 300W. The tower below makes sense if your models fit in 32GB, like the 28.60GB Qwen3.6-27B at Q8_0.

Corsair VENGEANCE a8200 (RTX 5090, 96GB)

Ryzen 9 9950X3D2, RTX 5090 32GB (1,792 GB/s), 96GB DDR5, 6TB, 1200W supply, Windows 11 Pro

US: price on Corsair's page
Before you spend
Match the memory to the models you run. Llama 3.3 70B at Q4_K_M is 42.52GB, so 64GB already holds it.
Check the OS and the software before you buy. The GB10 boxes are Arm Linux, vLLM has no native Windows build, and Ollama on a Ryzen AI Max+ 395 under Windows runs on Vulkan.
On a Ryzen AI Max+ 395 box the GPU's share of unified memory can be set in the BIOS.
At the time of writing the 128GB Framework Desktop is out of stock, the PRO 495 is on pre-order, and the MSI is temporarily out of stock on Amazon US.
FAQ
What is the best AI PC for running local LLMs?
Depending on what you need, it's a 128GB Ryzen AI Max+ 395 mini PC for value, a GB10 box such as the DGX Spark for CUDA, and the Mac Studio with M5 Ultra for the most memory and bandwidth of the machines here, at up to 512GB and 1.2 TB/s. If every model you run fits in 24GB, a used RTX 3090 in the PC you have is the better buy.

Can a mini PC run a 70B model?
Yes: Llama 3.3 70B at Q4_K_M is a 42.52GB file, which fits inside the 96GB GPU share of a 128GB Ryzen AI Max+ 395 box. It will write slowly, because a 70B is dense, and the Houtini review measured the dense 49B Nemotron-Super at 7.5 tok/s on the MSI PRO MAX EDGE AI+.

Is a DGX Spark or a Mac Studio better for local LLMs?
For CUDA and NVIDIA's own stack, it's the DGX Spark, with 128GB at 273 GB/s. The Mac Studio is better on bandwidth, at 614 GB/s on the top M5 Max and 1.2 TB/s on the M5 Ultra with up to 512GB.

ASUS Ascent GX10

Image: ASUS
Do Ryzen AI Max+ 395 mini PCs need Linux for local AI?
No: llama.cpp and Ollama both run on Windows 11 on these boxes using Vulkan, and LM Studio has a Windows build. vLLM does need Linux, because it has no native Windows build.

Is a graphics card faster than an AI PC?
For a model that fits in its VRAM, yes: an RTX 3090 has 936 GB/s of memory bandwidth, more than every machine here except the Mac Studio with M5 Ultra at 1.2 TB/s. Past 24GB, or 32GB on an RTX 5090, the card can't hold the model, and Llama 3.3 70B at Q4_K_M is 42.52GB.

Check the models you want to run against the memory you'd be paying for, using the VRAM calculator.

Prices read 27 November 2026. MyMiningRig may earn a commission on the buy links, at no cost to you (disclosure).
← Compare all AI PCs What will fit? →
```
