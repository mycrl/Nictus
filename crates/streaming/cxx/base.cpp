//
//  base.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "base.h"
#include <cstdlib>

char *copy_c_str(const std::string &source)
{
    char *dst = new char[source.size() + 1];
    strcpy(dst, source.c_str());
    return dst;
}
