// Read-only link queries on a worker thread. No scan or interface changes.
#include <linux/ethtool.h>
#include <linux/genetlink.h>
#include <linux/nl80211.h>
#include <linux/sockios.h>
#include <net/if.h>
#include <libmnl/libmnl.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

// Keep in sync with Link in pages/network_link.rs.
struct link_info {
    uint32_t rate;       // 100 kbit/s units, as in NL80211_RATE_INFO_BITRATE32
    uint32_t twisted_pair;
    uint32_t generation;
    uint32_t bands;      // bits 0..3: 2.4, 5, 6, 60 GHz
};

static void ethernet(const char *name, struct link_info *out)
{
    int fd = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    if (fd < 0)
        return;

    struct ifreq req = {0};
    strcpy(req.ifr_name, name);
    struct ethtool_value carrier = { .cmd = ETHTOOL_GLINK };
    req.ifr_data = (void *)&carrier;
    if (ioctl(fd, SIOCETHTOOL, &req) < 0 || !carrier.data)
        goto done;

    // First request asks the kernel how many words each of its three masks needs.
    _Alignas(struct ethtool_link_settings) unsigned char storage[
        sizeof(struct ethtool_link_settings) + 3 * 127 * sizeof(uint32_t)] = {0};
    struct ethtool_link_settings *settings = (void *)storage;
    settings->cmd = ETHTOOL_GLINKSETTINGS;
    req.ifr_data = (void *)settings;
    if (ioctl(fd, SIOCETHTOOL, &req) < 0 || settings->link_mode_masks_nwords >= 0
        || settings->link_mode_masks_nwords == -128)
        goto done;
    settings->link_mode_masks_nwords = -settings->link_mode_masks_nwords;
    if (ioctl(fd, SIOCETHTOOL, &req) < 0 || settings->link_mode_masks_nwords <= 0
        || settings->speed == (uint32_t)SPEED_UNKNOWN || settings->speed > UINT32_MAX / 10)
        goto done;
    out->rate = settings->speed * 10;
    // USB adapters may expose MII instead of TP. Require a matching copper
    // mode in the supported mask before attaching a BASE-T name.
    if (settings->port != PORT_TP && settings->port != PORT_MII)
        goto done;
    unsigned bit;
    switch (settings->speed) {
    case 10: bit = ETHTOOL_LINK_MODE_10baseT_Full_BIT; break;
    case 100: bit = ETHTOOL_LINK_MODE_100baseT_Full_BIT; break;
    case 1000: bit = ETHTOOL_LINK_MODE_1000baseT_Full_BIT; break;
    case 2500: bit = ETHTOOL_LINK_MODE_2500baseT_Full_BIT; break;
    case 5000: bit = ETHTOOL_LINK_MODE_5000baseT_Full_BIT; break;
    case 10000: bit = ETHTOOL_LINK_MODE_10000baseT_Full_BIT; break;
    default: goto done;
    }
    if (bit / 32 < (unsigned)settings->link_mode_masks_nwords)
        out->twisted_pair = (settings->link_mode_masks[bit / 32] >> (bit % 32)) & 1;
done:
    close(fd);
}

static uint32_t rate_info(const struct nlattr *nested, struct link_info *out)
{
    const struct nlattr *attr;
    uint32_t rate = 0, generation = 0;
    mnl_attr_for_each_nested(attr, nested) {
        switch (mnl_attr_get_type(attr)) {
        case NL80211_RATE_INFO_BITRATE32:
            if (!mnl_attr_validate(attr, MNL_TYPE_U32))
                rate = mnl_attr_get_u32(attr);
            break;
        case NL80211_RATE_INFO_BITRATE:
            if (!rate && !mnl_attr_validate(attr, MNL_TYPE_U16))
                rate = mnl_attr_get_u16(attr);
            break;
        case NL80211_RATE_INFO_EHT_MCS: generation = 7; break;
        case NL80211_RATE_INFO_HE_MCS: generation = 6; break;
        case NL80211_RATE_INFO_VHT_MCS: generation = 5; break;
        case NL80211_RATE_INFO_MCS: generation = 4; break;
        }
    }
    if (generation > out->generation)
        out->generation = generation;
    return rate;
}

static void station(const struct nlattr *info, struct link_info *out)
{
    const struct nlattr *attr;
    uint32_t tx = 0, rx = 0;
    mnl_attr_for_each_nested(attr, info) {
        switch (mnl_attr_get_type(attr)) {
        case NL80211_STA_INFO_TX_BITRATE: tx = rate_info(attr, out); break;
        case NL80211_STA_INFO_RX_BITRATE: rx = rate_info(attr, out); break;
        }
    }
    out->rate = tx ? tx : rx;
}

static void add_frequency(const struct nlattr *attr, struct link_info *out)
{
    if (mnl_attr_validate(attr, MNL_TYPE_U32))
        return;
    uint32_t mhz = mnl_attr_get_u32(attr);
    if (mhz >= 2400 && mhz <= 2500)
        out->bands |= 1;
    else if (mhz >= 4900 && mhz < 5925)
        out->bands |= 2;
    else if (mhz >= 5925 && mhz <= 7125)
        out->bands |= 4;
    else if (mhz >= 57000 && mhz <= 71000)
        out->bands |= 8;
}

static void wireless_attr(const struct nlattr *attr, struct link_info *out)
{
    const struct nlattr *link, *field;
    switch (mnl_attr_get_type(attr)) {
    case NL80211_ATTR_WIPHY_FREQ:
        add_frequency(attr, out);
        break;
    case NL80211_ATTR_MLO_LINKS:
        // Multi-link interfaces report channel information per link.
        mnl_attr_for_each_nested(link, attr) {
            mnl_attr_for_each_nested(field, link) {
                if (mnl_attr_get_type(field) == NL80211_ATTR_WIPHY_FREQ)
                    add_frequency(field, out);
            }
        }
        break;
    case NL80211_ATTR_STA_INFO:
        station(attr, out);
        break;
    }
}

// A fresh socket per sample has no subscriptions. We need only the first
// station response for a managed interface. Send the dump last.
static int query(struct mnl_socket *sock, uint16_t family, uint8_t cmd,
                 unsigned index, struct link_info *out)
{
    _Alignas(struct nlmsghdr) char buf[16384];
    struct nlmsghdr *msg = mnl_nlmsg_put_header(buf);
    msg->nlmsg_type = family;
    msg->nlmsg_flags = NLM_F_REQUEST | (cmd == NL80211_CMD_GET_STATION ? NLM_F_DUMP : 0);
    msg->nlmsg_seq = cmd;
    struct genlmsghdr *hdr = mnl_nlmsg_put_extra_header(msg, sizeof(*hdr));
    hdr->cmd = cmd;
    hdr->version = 1;
    if (family == GENL_ID_CTRL)
        mnl_attr_put_strz(msg, CTRL_ATTR_FAMILY_NAME, "nl80211");
    else
        mnl_attr_put_u32(msg, NL80211_ATTR_IFINDEX, index);
    if (mnl_socket_sendto(sock, msg, msg->nlmsg_len) < 0)
        return -1;
    int len = mnl_socket_recvfrom(sock, buf, sizeof(buf));
    if (len < 0 || !mnl_nlmsg_ok(msg, len) || msg->nlmsg_type != family
        || !mnl_nlmsg_seq_ok(msg, cmd) || mnl_nlmsg_get_payload_len(msg) < sizeof(*hdr))
        return -1;
    const struct nlattr *attr;
    mnl_attr_for_each(attr, msg, sizeof(*hdr)) {
        int type = mnl_attr_get_type(attr);
        if (family == GENL_ID_CTRL) {
            if (type == CTRL_ATTR_FAMILY_ID && !mnl_attr_validate(attr, MNL_TYPE_U16))
                return mnl_attr_get_u16(attr);
        } else {
            wireless_attr(attr, out);
        }
    }
    return 0;
}

void uflinux_link_info(const char *name, int wifi, struct link_info *out)
{
    if (!name[0] || strlen(name) >= IFNAMSIZ)
        return;
    if (!wifi) {
        ethernet(name, out);
        return;
    }
    unsigned index = if_nametoindex(name);
    if (!index)
        return;
    struct mnl_socket *sock = mnl_socket_open2(NETLINK_GENERIC, SOCK_CLOEXEC);
    if (!sock)
        return;
    struct timeval timeout = { .tv_usec = 250000 };
    if (!setsockopt(mnl_socket_get_fd(sock), SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout))
        && !mnl_socket_bind(sock, 0, MNL_SOCKET_AUTOPID)) {
        int family = query(sock, GENL_ID_CTRL, CTRL_CMD_GETFAMILY, 0, out);
        if (family >= GENL_MIN_ID) {
            query(sock, family, NL80211_CMD_GET_INTERFACE, index, out);
            query(sock, family, NL80211_CMD_GET_STATION, index, out);
        }
    }
    mnl_socket_close(sock);
}
