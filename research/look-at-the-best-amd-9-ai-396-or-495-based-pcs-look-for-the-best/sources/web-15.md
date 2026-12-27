# Web source

- URL: https://www.itechguides.com/bosgame-m5-ai-mini-desktop-review-ryzen-ai-max-395-performance-gaming-and-value
- Title: Bosgame M5 Review: Ryzen AI Max+ 395 Mini PC Tested
- Author(s): iTechGuides Team, @itech_guides
- Language: English
- Published (UTC): 2026-08-12T10:15:07+00:00
- Captured (UTC): 2026-12-25T02:22:54.686203353+00:00
- Relevance: Medium - multiple title terms match query


```text
iTechGuides is reader-supported. When you buy through links on our site, we may earn an affiliate commission. As an Amazon Associate I earn from qualifying purchases. Learn more

Verdict: The Bosgame M5 is a remarkably powerful compact workstation, but it is not a conventional low-power mini PC. Its Ryzen AI Max+ 395 processor combines 16 Zen 5 cores, Radeon 8060S integrated graphics, and an XDNA 2 NPU with up to 128GB of soldered LPDDR5X memory. That combination makes the M5 compelling for local-AI experimentation, rendering, software development, demanding multitasking, and 1080p gaming.

It is a conditional recommendation. Choose it when you specifically need high CPU and integrated-GPU performance plus a very large unified memory pool. Avoid it if you need upgradeable RAM, a discrete graphics card, quiet operation under sustained load, or enterprise-class serviceability. The 128GB version is the better long-term choice for local AI and large creative projects, but the price must be checked carefully because Bosgame and marketplace pricing can vary dramatically.

Bosgame M5 specifications at a glance
Component
Specification
Processor
AMD Ryzen AI Max+ 395; 16 cores, 32 threads; 3GHz base clock and up to 5.1GHz boost
Graphics
Integrated Radeon 8060S with 40 compute units; Bosgame lists a 2900MHz graphics frequency
NPU
AMD XDNA 2; up to 50 TOPS
Memory
96GB or 128GB LPDDR5X; soldered and not upgradeable
Graphics-memory allocation
AMD Variable Graphics Memory can assign up to 96GB of system memory to graphics workloads, subject to software and configuration support
Storage
2TB PCIe 4.0 NVMe SSD included; Notebookcheck reports two M.2-2280 positions
Networking
2.5Gb Ethernet, Wi-Fi 7, and Bluetooth 5.4 in the tested configuration
Video support
HDMI, three DisplayPort-capable outputs, USB-C DisplayPort output, and support for up to four monitors
Dimensions and weight
Approximately 200 × 215 × 57mm and 1.339kg before the power adapter
Power
240W adapter supplied with the tested unit; processor platform is specified at 55W default TDP with a configurable 45–120W range
The processor specifications above come from AMD’s official Ryzen AI Max+ 395 information and the Bosgame product listing. The port layout, storage slots, dimensions, weight, and tested power behavior come from Notebookcheck’s independent review of the M5. Exact components can change between retail batches, so verify the listing for the specific unit you plan to buy.

What makes the Bosgame M5 unusual?
The M5’s appeal is not just its 16-core CPU. Its Ryzen AI Max+ 395 platform combines a high-end mobile-class processor with a large integrated GPU and fast unified memory. In a typical integrated-graphics computer, the GPU has access to a relatively small portion of system memory and is constrained by the design of an ordinary office processor. The M5 has a much larger graphics engine and a 256-bit LPDDR5X memory interface capable of up to 8000MT/s.

AMD’s Variable Graphics Memory feature can make as much as 96GB of system memory available to compatible graphics workloads. That is particularly interesting for local AI models, large textures, 3D scenes, and other workloads that are limited by graphics memory rather than CPU performance. However, this is still shared system memory, not dedicated VRAM on a discrete graphics card. Actual results depend on memory bandwidth, model quantization, drivers, application support, and whether the software uses the GPU, CPU, or NPU efficiently.

The M5 should therefore be viewed as a compact workstation with unusually capable integrated graphics. Calling it a souped-up office mini PC understates what it can do; calling it a replacement for every desktop graphics card overstates it.

CPU, GPU, and workstation performance
The Ryzen AI Max+ 395 has 16 Zen 5 cores and 32 threads, with a listed 3GHz base clock and up to 5.1GHz boost. That gives the M5 enough processing headroom for compiling software, running several virtualized or containerized services, processing media, performing simulations, and keeping many demanding applications open at once.

Notebookcheck’s testing places the M5 among the most powerful mini PCs of its generation. The review found strong performance in CPU workloads, 3D rendering, workstation applications, gaming, and AI-related tests. It also reported stable CPU, GPU, and SSD performance during sustained workloads rather than a dramatic collapse after a short burst.

The Radeon 8060S is the more important differentiator for many buyers. It is a large integrated GPU with 40 compute units, and Notebookcheck found its results comparable to an RTX 4070 laptop GPU in many benchmarks. That comparison is useful for showing the M5’s class of performance, but it is not a universal equivalence. Results vary by game, resolution, driver, power limit, ray-tracing workload, and whether the comparison system has faster or dedicated graphics memory.

For rendering and creative work, the M5 can offer an unusually capable small-form-factor system without the size and cabling of a discrete graphics desktop. The trade-off is that the CPU and GPU share memory and thermal headroom. A conventional desktop with a discrete GPU remains easier to upgrade and may be substantially faster in applications optimized for NVIDIA CUDA or dedicated graphics memory.

Local AI: the 128GB configuration matters
The 128GB model is the more defensible purchase for local AI. With up to 96GB potentially assignable through Variable Graphics Memory, it offers a much larger addressable graphics-memory pool than most integrated-graphics PCs. That can make it possible to experiment with larger quantized language models, image-generation workloads, or development environments that would otherwise exceed the memory capacity of a typical mini PC.

That does not mean every local model will run well, or that every application will automatically use the full pool. Before buying, check the requirements for the exact framework and model you intend to use. Important questions include whether the application supports AMD graphics, whether it uses ROCm, Vulkan, or DirectML, how much memory the quantized model requires, and whether the workload can use the XDNA 2 NPU.

The NPU is also easy to misunderstand. AMD rates the XDNA 2 unit at up to 50 TOPS, but an NPU rating is not a guarantee of faster local-LLM inference. Many AI applications still use the CPU or GPU, and NPU support must be implemented by the operating system and application. AMD’s references to LM Studio and other local-AI scenarios establish intended use cases, not independent benchmarks for every model.

In practical terms, the M5 is attractive to developers and enthusiasts who are willing to configure their software stack. It is less suitable for someone who expects to install any AI application and receive plug-and-play performance comparable with a CUDA-based desktop GPU.

Gaming performance
The M5 is one of the more capable integrated-gaming systems available in its class. Notebookcheck’s game testing includes several modern titles that exceeded 60 frames per second at 1080p using selected presets. More demanding games require compromises such as reduced quality settings, upscaling, or frame-generation features where supported.

That makes the M5 a strong 1080p gaming machine and a credible compact gaming desktop. It can also handle some higher-resolution gaming, but the sensible target is not maximum settings in every new release. Ray tracing, demanding 4K games, and future-proofing favor a discrete-GPU desktop.

The right description is high-end integrated gaming, not universal desktop-GPU replacement. Buyers who value a small enclosure and do not need a graphics-card upgrade path may find the compromise worthwhile. Enthusiasts who want maximum frame rates, broad CUDA support, or the ability to replace the GPU later should choose a larger system.

Memory and storage: the crucial buying decision
Soldered memory cannot be upgraded
The M5’s LPDDR5X memory is soldered to the motherboard. The 96GB and 128GB versions are therefore not stepping stones to a later RAM upgrade; the capacity selected at purchase is the capacity you will keep.

This is the most important configuration decision. The 96GB model is already excessive for ordinary office work, web browsing, and media playback. It can also be sufficient for many development, gaming, and creative workloads. The 128GB model makes more sense for local AI, large video or 3D projects, multiple virtual machines, heavy multitasking, and buyers who want maximum long-term headroom.

Do not choose the cheaper model assuming that additional RAM can be installed later. The SSD can be expanded; the memory cannot.

Two internal SSD positions are useful
The reviewed M5 included a 2TB Kingston NVMe drive. Notebookcheck measured approximately 3266MB/s sequential read and 2562MB/s sequential write in AS SSD. Those results are adequate for demanding desktop work, game libraries, project files, and model storage, although the tested drive was not the fastest among the comparison systems.

Notebookcheck reports that the chassis can accommodate up to two M.2-2280 SSDs. A second M.2 SSD can be useful for separating the operating system from project files, scratch data, games, or local models. It is optional rather than a required purchase, and buyers should confirm the exact slot layout and included hardware before ordering a drive.

If you prefer not to open the chassis, a USB4 external SSD or USB4 NVMe enclosure provides a portable expansion route. The M5’s USB4 ports make fast external storage practical, although external drives remain dependent on enclosure quality, cooling, cable quality, and the performance of the installed SSD.

Ports, displays, and networking
The M5 has a broader selection of connectivity than many compact computers. Notebookcheck lists two USB 2.0 ports, three USB Gen 2 ports, two USB4 ports rated at 40Gbps, two connections described as Thunderbolt-compatible, one HDMI output, three DisplayPort-capable outputs, two combination audio jacks, and an SDXC UHS-II card reader.

USB-C video output allows the M5 to operate with up to four monitors according to the review. The processor platform itself supports DisplayPort 2.1, HDMI 2.1, USB-C DisplayPort Alternate Mode, and up to four displays, but the exact capability of each physical output is determined by Bosgame’s implementation. Check the product listing if you require a particular resolution, refresh rate, or multi-monitor arrangement.

For a multi-screen desk, a USB4 dock can simplify the connection of peripherals, storage, and displays, while a suitable DisplayPort monitor can take advantage of the M5’s video outputs. Neither accessory is necessary to operate the computer. A dock is most useful for users who regularly connect and disconnect a laptop-style desk setup; a direct cable connection is often simpler for a fixed workstation.

The tested configuration includes 2.5Gb Ethernet, Wi-Fi 7, and Bluetooth 5.4. That combination is well suited to network-attached storage, large local file transfers, wireless peripherals, and high-bandwidth home or studio networks. Wireless modules and other components can be substituted between production batches, so confirm the exact retail specification rather than relying only on a generic product title.

Design and serviceability
At approximately 200 × 215 × 57mm, the M5 is compact compared with a tower workstation but noticeably larger than the smallest NUC-style computers. The tested unit weighs about 1.339kg before its power adapter and includes a vertical stand. The size is a reasonable trade for the powerful processor, large cooling system, and extensive port selection.

Notebookcheck describes a sturdy enclosure with a plastic core and metal top and bottom panels. The review also credits the M5 with a high-quality feel, several performance modes, and RGB lighting that can be controlled without additional software.

Serviceability is less impressive. The soldered memory limits future upgrades, BIOS options are reportedly limited, and maintenance access is not as flexible as it would be on a self-built desktop or a more modular workstation. This matters because the M5 is powerful enough that long-term ownership may involve storage replacement, cleaning, thermal maintenance, or troubleshooting.

Thermals, power consumption, and noise
The M5’s performance comes with power and cooling requirements. AMD lists a 55W default TDP for the Ryzen AI Max+ 395, with a configurable range of 45–120W. In Notebookcheck’s performance-mode testing, the system reached approximately 140W during short bursts and about 120W under sustained load. The tested unit used a substantial 240W external power supply.

Notebookcheck measured about 25dB(A) at idle and 48.8dB(A) under load. Quiet mode reduced the measured noise to approximately 44dB(A), but with some performance loss. These figures describe the tested review configuration and environment, not a guarantee for every unit or room.

The practical takeaway is straightforward: the M5 can be unobtrusive during light work, but it is audible during long renders, game sessions, AI inference, and benchmarks. It should not be sold as a silent mini PC. Buyers who work beside the system in a quiet room should consider the quiet mode and accept the associated performance trade-off.

Price, warranty, and configuration cautions
The M5’s value depends heavily on the price at the time of purchase. Notebookcheck’s review configuration was listed at $1,699, while an official US-facing Bosgame page displayed a $2,999 sale price for the 128GB/2TB version when the research was collected. Marketplace listings have also varied substantially. These figures come from different points in time and may represent different sellers, regions, promotions, or warranty arrangements; they should not be treated as a permanent price history.

Before ordering, compare the actual configuration and total delivered cost. Check:

Whether the listing is for 96GB or 128GB of memory.
Whether the included SSD is 2TB and whether it is PCIe 4.0.
The seller’s return period and warranty process.
Shipping origin, customs duties, VAT, and brokerage charges.
The operating system included with that specific listing.
The wireless module, memory speed, SSD model, and included power adapter.
Whether replacement parts and technical support are realistically available in your country.
Notebookcheck notes that manufacturer-listed prices may exclude customs duties and VAT. A seemingly attractive import price can become less competitive after taxes, delivery charges, and the risk of sending a defective unit back internationally.

If you are ready to buy, compare the Bosgame M5 AI mini desktop against other Ryzen AI Max+ 395 systems before paying a marketplace premium. The M5 is most compelling when its price is close to competing Strix Halo machines and when the seller provides clear warranty and return terms.

Who should buy the Bosgame M5?
Local-AI developers and enthusiasts: especially those who can use the 128GB model and are prepared to verify application and AMD-GPU support.
Creative professionals: users working with rendering, media, large projects, or demanding multitasking who need a compact workstation.
Software developers: buyers who compile large projects, run containers or virtual machines, and value a high core count.
Compact gaming-PC buyers: users who mainly target 1080p gaming and prefer integrated graphics over a larger discrete-GPU system.
Multi-monitor workstation users: people who can use the M5’s USB4, display, networking, and storage connectivity.
Who should choose something else?
Ordinary office users: browsing, email, documents, and video playback do not justify this level of hardware.
GPU enthusiasts: a discrete graphics desktop remains better for maximum ray tracing, 4K gaming, CUDA workloads, and future graphics upgrades.
Upgrade-focused buyers: soldered memory and limited maintenance options are poor matches for people who expect to replace or expand major components.
Quiet-workspace buyers: the M5 is not silent under sustained load.
Enterprise and fleet buyers: support, serviceability, warranty handling, and component consistency should be verified carefully before choosing a boutique mini-PC brand.
96GB or 128GB: which model makes sense?
Choose 96GB if…
Choose 128GB if…
You want strong gaming, development, rendering, or multitasking performance without paying for maximum capacity.
You plan to run larger local-AI models, multiple virtual machines, or large creative projects.
Your applications are not limited by memory and you expect to use the M5 mainly as a general workstation.
You want the largest possible unified memory pool and cannot tolerate an upgrade limitation later.
The 128GB model carries a substantial price premium that would be better spent on storage or another system.
The price difference is reasonable and the extra capacity directly matches your workload.
For most buyers, the 128GB choice is not about making web browsing faster. It is about preserving access to larger datasets, models, scenes, and simultaneous workloads. Since there is no later RAM upgrade, buyers with a clear local-AI or workstation use case should lean toward 128GB.

Practical pre-purchase and setup checklist
Identify the exact SKU. Confirm memory capacity, SSD capacity, wireless standard, operating system, and power adapter in the seller’s listing.
Calculate the landed price. Include VAT, customs, delivery, and any return-shipping risk.
Check software compatibility. For local AI, verify the framework, GPU backend, quantization, and model-memory requirements before assuming the M5 will run the workload.
Plan storage separately from memory. The SSD can be expanded through the second M.2 position or externally; RAM cannot.
Test the system during the return window. Confirm that all displays, USB4 devices, networking, the card reader, Bluetooth peripherals, and both storage positions work as expected.
Evaluate noise in your real workspace. Performance mode is useful for demanding work but is audible; quiet mode reduces noise at the cost of some performance.
Keep the seller’s documentation. For a less serviceable mini PC, the exact model, serial number, warranty terms, and component list are valuable if a repair or return becomes necessary.
Final verdict
The Bosgame M5 is a high-end mini workstation disguised by its compact enclosure. The Ryzen AI Max+ 395, Radeon 8060S, fast LPDDR5X memory, two reported M.2 positions, USB4 connectivity, multi-monitor support, Wi-Fi 7, and 2.5GbE give it a capability level that ordinary mini PCs cannot approach.

Its limitations are equally clear: the memory is permanently soldered, the BIOS and maintenance options are limited, sustained performance produces fan noise and high power draw, and pricing can fluctuate from compelling to difficult to justify. The M5 is recommended with conditions. Buy the 128GB model when local AI, creative workloads, or heavy multitasking genuinely require it, and compare the complete delivered price and warranty against competing Ryzen AI Max+ 395 systems. For basic productivity, buy something cheaper. For maximum gaming performance, CUDA, or upgradeability, use a desktop with a discrete graphics card.

Frequently Asked Questions
Is the Bosgame M5 a good ordinary office computer?
It will handle office work easily, but it is excessive for browsing, documents, email, and video playback. A less expensive mini PC is a better value unless you also need workstation, AI, rendering, or gaming performance.

Can the Bosgame M5 RAM be upgraded?
No. The LPDDR5X memory is soldered. Choose 96GB or 128GB at purchase; the capacity cannot be increased later.

Can the M5 run local AI models?
Yes, it is unusually well suited to local-AI experimentation because AMD Variable Graphics Memory can make up to 96GB of system memory available to compatible graphics workloads. Actual performance depends on the model, quantization, drivers, and whether the application supports AMD GPU or NPU acceleration.

Is the Radeon 8060S equivalent to an RTX 4070?
Notebookcheck found comparable results to an RTX 4070 laptop GPU in many benchmarks, but that is not a universal equivalence. NVIDIA remains preferable for broad CUDA support, and performance varies by game and application.

Is the Bosgame M5 silent?
No. It can be quiet during light use, but Notebookcheck measured approximately 48.8dB(A) under load and about 44dB(A) in quiet mode, with some performance reduction.

The Bottom Line
Bottom line: The Bosgame M5 is worth considering when you need desktop-class CPU performance, unusually strong integrated graphics, and up to 128GB of unified memory in a compact enclosure. The 128GB version is the logical pick for serious local AI and large projects. Do not buy it for basic office work, and do not pay a large premium without comparing competing systems, warranty terms, taxes, and return conditions.

For brands · Sponsor this article
Your product in “Bosgame M5 AI Mini Desktop Review”?
One sentence naming your product in this article, a sponsored pick, or an article of your own. Tell us what you sell and we reply by email.
Spot an error? Send a correction
```
