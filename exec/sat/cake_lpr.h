/* The compiler reads this before basis_ffi.c, the part of cake_lpr in C. The verified part is the machine code in
   cake_lpr.S, and nothing in here changes it. */
#include <malloc.h>

/* The one piece of memory that the verified part works in. Windows has this function under another name, with the two
   numbers the other way round. Nothing gives the memory back before the program ends. */
#define aligned_alloc(alignment, size) _aligned_malloc(size, alignment)

/* The verified part calls C as Linux does. For Windows, cake_lpr.S has a few lines for each function that put the
   arguments where C looks for them. It has them for this one as well and does not use them. Without this line the
   program would end with whatever number happens to be there. */
void __attribute__((sysv_abi)) cml_exit(int);
