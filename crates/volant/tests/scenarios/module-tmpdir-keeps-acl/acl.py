"""`acl.py set FILE...` gives each file `user:65534:rwx` with a mask of `rwx`, over a mode of 0644;
`acl.py get FILE...` prints each file's mode and the bytes of its ACL."""
import os
import struct
import sys

NAME = "system.posix_acl_access"
NOBODY, NONE = 65534, 0xFFFFFFFF
# user::rw-, user:65534:rwx, group::r--, mask::rwx, other::r--
ENTRIES = [(1, 6, NONE), (2, 7, NOBODY), (4, 4, NONE), (16, 7, NONE), (32, 4, NONE)]
ACL = struct.pack("<I", 2) + b"".join(struct.pack("<HHI", *entry) for entry in ENTRIES)

for path in sys.argv[2:]:
    if sys.argv[1] == "set":
        os.setxattr(path, NAME, ACL)
    else:
        kept = NAME in os.listxattr(path) and os.getxattr(path, NAME) == ACL
        print("%s %o %s" % (os.path.basename(path), os.stat(path).st_mode & 0o7777, kept))
