// Native API observations only. Work inside the newly created empty scratch
// directory supplied by the workflow. No concurrent actor or foreign path.
#include <sys/clonefile.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#define REQUIRE(expr) do { if (!(expr)) { fprintf(stderr,"failed %s:%d: %s (errno=%d)\n",__FILE__,__LINE__,#expr,errno); return 1; } } while (0)
static void sync_observation(const char *operation, int result) {
    int saved = result == -1 ? errno : 0;
    printf("%s rc=%d errno=%d\n",operation,result,saved);
}
int main(int argc, char **argv) {
    REQUIRE(argc == 2);
    int parent = open(argv[1], O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    REQUIRE(parent >= 0);
    struct statfs v;
    REQUIRE(fstatfs(parent,&v)==0);
    printf("filesystem=%s local=%d\n",v.f_fstypename,!!(v.f_flags&MNT_LOCAL));
    REQUIRE(strcmp(v.f_fstypename,"apfs")==0 && (v.f_flags&MNT_LOCAL));
    int fd = openat(parent,"source",O_RDWR|O_CREAT|O_EXCL|O_CLOEXEC,0600);
    REQUIRE(fd >= 0);
    const char payload[] = "rf2025";
    REQUIRE(write(fd,payload,sizeof(payload)) == sizeof(payload));
    errno=0; sync_observation("source/fsync",fsync(fd));
    errno=0; sync_observation("source/F_FULLFSYNC",fcntl(fd,F_FULLFSYNC));
    REQUIRE(fclonefileat(fd,parent,"clone",0)==0);
    int clone=openat(parent,"clone",O_RDONLY|O_NOFOLLOW|O_CLOEXEC);
    REQUIRE(clone >= 0);
    char out[sizeof(payload)];
    REQUIRE(pread(clone,out,sizeof(out),0)==sizeof(out) && memcmp(out,payload,sizeof(out))==0);
    struct stat a,b,z;
    REQUIRE(fstat(fd,&a)==0 && fstat(clone,&b)==0 && a.st_dev==b.st_dev && a.st_ino!=b.st_ino);
    errno=0; REQUIRE(fclonefileat(fd,parent,"clone",0)==-1 && errno==EEXIST);
    printf("fclonefileat: equal bytes, distinct inode; existing clone refused EEXIST\n");
    REQUIRE(linkat(parent,"source",parent,"hardlink",0)==0);
    REQUIRE(fstatat(parent,"hardlink",&z,AT_SYMLINK_NOFOLLOW)==0 && z.st_dev==a.st_dev && z.st_ino==a.st_ino);
    errno=0; REQUIRE(renameatx_np(parent,"source",parent,"clone",RENAME_EXCL)==-1 && errno==EEXIST);
    REQUIRE(fstatat(parent,"clone",&z,AT_SYMLINK_NOFOLLOW)==0 && z.st_dev==b.st_dev && z.st_ino==b.st_ino);
    REQUIRE(renameatx_np(parent,"hardlink",parent,"renamed",RENAME_EXCL)==0);
    REQUIRE(fstatat(parent,"renamed",&z,AT_SYMLINK_NOFOLLOW)==0 && z.st_dev==a.st_dev && z.st_ino==a.st_ino);
    printf("linkat/renameatx_np: named input, same object; EEXIST retained destination\n");
    errno=0; sync_observation("directory/fsync",fsync(parent));
    errno=0; sync_observation("directory/F_FULLFSYNC",fcntl(parent,F_FULLFSYNC));
    REQUIRE(close(clone)==0 && close(fd)==0 && close(parent)==0);
    return 0;
}
